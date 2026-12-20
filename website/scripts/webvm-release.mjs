import { createHash } from 'node:crypto';

const releases = 'https://api.github.com/repos/immane/nxa/releases';
const name = 'nxa-i686-linux-musl';

function packageAsset(release) {
  return release.assets.find(asset => asset.name === name);
}

export async function downloadWebVmPackage(maxBytes, request = fetch) {
  const get = url => request(url, { signal: AbortSignal.timeout(60_000) });
  const latest = await get(`${releases}/latest`);
  if (!latest.ok && latest.status !== 404) throw new Error(`GitHub Latest: HTTP ${latest.status}`);
  let release = latest.ok ? await latest.json() : null;
  // During the beta period Latest may be absent or predate the WebVM package.
  if (!release || !packageAsset(release)) {
    const list = await get(releases);
    if (!list.ok) throw new Error(`GitHub releases: HTTP ${list.status}`);
    release = (await list.json()).find(item => !item.draft && packageAsset(item));
    if (!release) return null;
  }

  const tag = release.tag_name;
  const { size, digest } = packageAsset(release);
  if (!/^v[0-9][0-9A-Za-z.-]*$/.test(tag) || !Number.isSafeInteger(size)
      || size < 1 || size > maxBytes || !/^sha256:[0-9a-f]{64}$/.test(digest)) {
    throw new Error(`Invalid WebVM release metadata for ${tag}`);
  }
  // Pin the selected tag so a concurrent release cannot change the download.
  const response = await get(`https://github.com/immane/nxa/releases/download/${tag}/${name}`);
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
