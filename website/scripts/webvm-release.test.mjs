import assert from 'node:assert/strict';
import test from 'node:test';
import { downloadWebVmPackage, latestMacDmg } from './webvm-release.mjs';

test('reports the exact macOS arm64 DMG size without downloading the asset', async () => {
  const result = await latestMacDmg(async url => {
    assert.ok(url.endsWith('/releases/latest'));
    return Response.json({ tag_name: 'v1.2.3', assets: [
      { name: 'nxa-1.2.3-aarch64-apple-darwin.dmg.sha256', size: 98 },
      { name: 'nxa-1.2.3-x86_64-apple-darwin.dmg', size: 500 },
      { name: 'nxa-1.2.3-aarch64-apple-darwin.dmg', size: 1234567 },
    ] });
  });
  assert.deepEqual(result, { tag: 'v1.2.3', size: 1234567 });
});

test('uses a published beta when Latest is absent, skipping drafts and mismatched versions', async () => {
  const beta = { tag_name: 'v1.0.0-beta.2', prerelease: true,
    assets: [{ name: 'nxa-1.0.0-beta.2-aarch64-apple-darwin.dmg', size: 42 }] };
  const result = await latestMacDmg(async url => url.endsWith('/latest')
    ? new Response(null, { status: 404 })
    : Response.json([
      { ...beta, draft: true, assets: [{ ...beta.assets[0], size: 100 }] },
      { ...beta, tag_name: 'v1.0.0-beta.3' },
      beta,
    ]));
  assert.deepEqual(result, { tag: beta.tag_name, size: 42 });
});

const release = {
  tag_name: 'v1.0.0',
  assets: [{
    name: 'nxa-i686-linux-musl',
    size: 3,
    digest: 'sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad',
  }],
};

test('downloads the exact Latest tag and verifies its content', async () => {
  const pkg = await downloadWebVmPackage(3, async url => {
    if (url.endsWith('/latest')) return Response.json(release);
    assert.equal(url, 'https://github.com/immane/nxa/releases/download/v1.0.0/nxa-i686-linux-musl');
    return new Response('abc');
  });
  assert.equal(pkg.version, '1.0.0');
  assert.equal(pkg.data.toString(), 'abc');
});

test('checks prereleases when Latest lacks the guest executable', async () => {
  const pkg = await downloadWebVmPackage(3, async (url, options) => {
    const auth = new Headers(options.headers).get('authorization');
    if (new URL(url).hostname === 'api.github.com') {
      assert.equal(auth, 'Bearer fixture');
      assert.equal(options.redirect, 'error');
      if (url.endsWith('/latest')) return Response.json({ assets: [] });
      assert.equal(url, 'https://api.github.com/repos/immane/nxa/releases');
      return Response.json([{ ...release, tag_name: 'v2.0.0-beta.1', prerelease: true }]);
    }
    assert.equal(auth, null);
    return new Response('abc');
  }, 'fixture');
  assert.equal(pkg.version, '2.0.0-beta.1');
});

test('rejects corrupt or oversized packages instead of publishing them', async () => {
  for (const body of ['abd', 'abcd', 'ab']) {
    await assert.rejects(downloadWebVmPackage(3, async url =>
      url.endsWith('/latest') ? Response.json(release) : new Response(body)
    ), /mismatch|Oversized/);
  }
});
