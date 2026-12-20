#!/usr/bin/env node
// Prepare generated public assets for the Next.js site:
// - copy the browser VM modules, marketing assets and the trusted nxa Web shell
// - optionally stage dist/webvm artifacts + a runtime /webvm/config.json
// Generated files live under website/public/* (gitignored).

import fs from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const websiteRoot = path.resolve(here, '..');
const repoRoot = path.resolve(websiteRoot, '..');
const publicRoot = path.join(websiteRoot, 'public');

async function copyDir(source, target, filter = () => true) {
  await fs.rm(target, { recursive: true, force: true });
  await fs.mkdir(path.dirname(target), { recursive: true });
  await fs.cp(source, target, {
    recursive: true,
    filter: (entry) => !entry.endsWith(path.sep + '.DS_Store') && filter(entry),
  });
}

async function exists(file) {
  try {
    await fs.access(file);
    return true;
  } catch {
    return false;
  }
}

async function prepareModules() {
  for (const sub of ['vm', 'bridge', 'storage']) {
    await copyDir(
      path.join(websiteRoot, 'lib', sub),
      path.join(publicRoot, 'webvm', 'lib', sub),
    );
  }
  await copyDir(path.join(websiteRoot, 'assets'), path.join(publicRoot, 'assets'));
}

async function prepareNxaWebShell() {
  const source = path.join(repoRoot, 'crates', 'nxa-server', 'web');
  const target = path.join(publicRoot, 'nxa-web');
  await copyDir(source, path.join(target, 'assets'));
  let index = await fs.readFile(path.join(source, 'index.html'), 'utf8');
  index = index.replaceAll('/assets/', '/nxa-web/assets/');
  index = index.replace(
    '<script type="module" src="/nxa-web/assets/app.js"></script>',
    '<script src="/nxa-web/transport-shim.js?bridge=2"></script>\n  <script type="module" src="/nxa-web/assets/app.js"></script>',
  );
  await fs.writeFile(path.join(target, 'index.html'), index);
  let app = await fs.readFile(path.join(source, 'app.js'), 'utf8');
  app = app.replace(
    "if (desktopMode !== 'app' && 'serviceWorker' in navigator) {",
    'if (false) {',
  );
  await fs.writeFile(path.join(target, 'assets', 'app.js'), app);
  await fs.copyFile(
    path.join(websiteRoot, 'scripts', 'nxa-web-transport-shim.js'),
    path.join(target, 'transport-shim.js'),
  );
}

async function prepareWebVmAssets() {
  const dist = path.join(repoRoot, 'dist', 'webvm');
  const manifestPath = path.join(dist, 'manifest.json');
  const outConfig = path.join(publicRoot, 'webvm', 'config.json');
  if (!(await exists(manifestPath))) {
    await fs.rm(outConfig, { force: true });
    console.warn('prepare-site: dist/webvm/manifest.json absent; WebVM demo stays unavailable on this build');
    return;
  }
  const manifest = JSON.parse(await fs.readFile(manifestPath, 'utf8'));
  const assetDir = path.join(publicRoot, 'webvm-assets');
  await fs.mkdir(assetDir, { recursive: true });
  for (const name of ['nxa-webvm-bzImage', 'nxa-webvm-rootfs.cpio.gz', 'nxa-i686-linux-musl', 'manifest.json']) {
    await fs.copyFile(path.join(dist, name), path.join(assetDir, name));
  }
  const v86Source = process.env.NXA_WEBVM_V86_DIR;
  const firmwareSource = process.env.NXA_WEBVM_FIRMWARE_DIR;
  if (v86Source) {
    await fs.mkdir(path.join(publicRoot, 'webvm', 'v86'), { recursive: true });
    await fs.copyFile(path.join(v86Source, 'build', 'libv86.mjs'), path.join(publicRoot, 'webvm', 'v86', 'libv86.mjs'));
    await fs.copyFile(path.join(v86Source, 'build', 'v86.wasm'), path.join(publicRoot, 'webvm', 'v86', 'v86.wasm'));
  }
  if (firmwareSource) {
    await fs.mkdir(path.join(publicRoot, 'webvm', 'firmware'), { recursive: true });
    await fs.copyFile(path.join(firmwareSource, 'seabios.bin'), path.join(publicRoot, 'webvm', 'firmware', 'seabios.bin'));
    await fs.copyFile(path.join(firmwareSource, 'vgabios.bin'), path.join(publicRoot, 'webvm', 'firmware', 'vgabios.bin'));
  }
  const haveV86 = await exists(path.join(publicRoot, 'webvm', 'v86', 'libv86.mjs'))
    && await exists(path.join(publicRoot, 'webvm', 'v86', 'v86.wasm'))
    && await exists(path.join(publicRoot, 'webvm', 'firmware', 'seabios.bin'))
    && await exists(path.join(publicRoot, 'webvm', 'firmware', 'vgabios.bin'));
  if (!haveV86) {
    await fs.rm(outConfig, { force: true });
    console.warn('prepare-site: v86 assets absent (set NXA_WEBVM_V86_DIR/NXA_WEBVM_FIRMWARE_DIR); WebVM demo stays unavailable on this build');
    return;
  }
  const config = {
    protocolVersion: 1,
    guestBuildId: manifest.guestBuildId,
    v86: {
      moduleUrl: '/webvm/v86/libv86.mjs',
      wasmUrl: '/webvm/v86/v86.wasm',
      biosUrl: '/webvm/firmware/seabios.bin',
      vgaBiosUrl: '/webvm/firmware/vgabios.bin',
    },
    kernelUrl: '/webvm-assets/nxa-webvm-bzImage',
    initrdUrl: '/webvm-assets/nxa-webvm-rootfs.cpio.gz',
    kernelSha256: manifest.image.kernel.sha256,
    initrdSha256: manifest.image.rootfs.sha256,
    package: {
      url: '/webvm-assets/nxa-i686-linux-musl',
      bytes: manifest.package.bytes,
      sha256: manifest.package.sha256,
    },
    cmdline: manifest.image.cmdline,
    memoryBytes: manifest.image.memoryBytes,
    allowedPorts: manifest.channels?.guestPortProxy?.allowedPorts ?? [],
    providerBridge: {
      mode: 'direct',
      allowedOrigins: manifest.providerBridge?.allowedOrigins ?? [],
    },
    checkpoint: {
      enabled: true,
      namespace: 'nxa-webvm-demo',
      autoSaveMs: 60000,
      maxGenerations: 2,
      recoverWorkspaceOnMismatch: false,
      saveInitial: true,
    },
    installTimeoutMs: 90000,
    bootTimeoutMs: 60000,
  };
  await fs.mkdir(path.dirname(outConfig), { recursive: true });
  await fs.writeFile(outConfig, `${JSON.stringify(config, null, 2)}\n`);
  console.log('prepare-site: staged WebVM manifest/config and browser assets');
}

await fs.mkdir(publicRoot, { recursive: true });
await prepareModules();
await prepareNxaWebShell();
await prepareWebVmAssets();
console.log('prepare-site: public assets ready');
