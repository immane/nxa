import { createHash } from 'node:crypto';

const releases = 'https://api.github.com/repos/immane/nxa/releases';
const name = 'nxa-i686-linux-musl';

function packageAsset(release) {
  return release.assets.find(asset => asset.name === name);
}

async function findRelease(hasAsset, request, token, timeout) {
  // Only release metadata needs the CI token. Asset redirects stay anonymous.
  const metadata = url => request(url, {
    signal: AbortSignal.timeout(timeout),
    headers: token ? { Authorization: `Bearer ${token}` } : {},
    redirect: 'error',
  });
  const latest = await metadata(`${releases}/latest`);
  if (!latest.ok && latest.status !== 404) throw new Error(`GitHub Latest: HTTP ${latest.status}`);
  const release = latest.ok ? await latest.json() : null;
  if (release && !release.draft && hasAsset(release)) return release;
  // During the beta period Latest may be absent or predate the asset.
  const list = await metadata(releases);
  if (!list.ok) throw new Error(`GitHub releases: HTTP ${list.status}`);
  return (await list.json()).find(item => !item.draft && hasAsset(item));
}

function macDmg(release) {
  const tag = release.tag_name;
  if (typeof tag !== 'string' || !/^v[0-9][0-9A-Za-z.-]*$/.test(tag)) return null;
  const filename = `nxa-${tag.slice(1)}-aarch64-apple-darwin.dmg`;
  return release.assets.find(asset => asset.name === filename);
}

export async function latestMacDmg(request = fetch, token = process.env.NXA_WEBVM_GITHUB_TOKEN) {
  const release = await findRelease(macDmg, request, token, 5000);
  if (!release) return null;
  const { size } = macDmg(release);
  if (!Number.isSafeInteger(size) || size < 1) throw new Error('Invalid macOS DMG size');
  return { tag: release.tag_name, size };
}

export async function downloadWebVmPackage(maxBytes, request = fetch, token = process.env.NXA_WEBVM_GITHUB_TOKEN) {
  const release = await findRelease(packageAsset, request, token, 60_000);
  if (!release) return null;

  const tag = release.tag_name;
  const { size, digest } = packageAsset(release);
  if (!/^v[0-9][0-9A-Za-z.-]*$/.test(tag) || !Number.isSafeInteger(size)
      || size < 1 || size > maxBytes || !/^sha256:[0-9a-f]{64}$/.test(digest)) {
    throw new Error(`Invalid WebVM release metadata for ${tag}`);
  }
  // Pin the selected tag so a concurrent release cannot change the download.
  const response = await request(`https://github.com/immane/nxa/releases/download/${tag}/${name}`, {
    signal: AbortSignal.timeout(60_000),
  });
  if (!response.ok) throw new Error(`WebVM ${tag}: HTTP ${response.status}`);
  const data = Buffer.alloc(size);
  let offset = 0;
  for await (const chunk of response.body) {
    if (offset + chunk.length > size) throw new Error('Oversized WebVM package');
    data.set(chunk, offset);
    offset += chunk.length;
  }
  const sha256 = createHash('sha256').update(data).digest('hex');
  if (offset !== size || `sha256:${sha256}` !== digest) {
    throw new Error(`WebVM ${tag} size or SHA-256 mismatch`);
  }
  return { data, sha256, version: tag.slice(1) };
}
