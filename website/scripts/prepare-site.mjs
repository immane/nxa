#!/usr/bin/env node
// Prepare generated public assets for the Next.js site:
// - copy the browser VM modules, marketing assets and the trusted nxa Web shell
// - stage local or bundled WebVM artifacts and generate /webvm/config.json
// Generated files live under website/public/* (gitignored).

import { createHash } from 'node:crypto';
import fs from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { brotliCompressSync, constants as zlibConstants } from 'node:zlib';
import { downloadWebVmPackage } from './webvm-release.mjs';
import { patchNxaWebConfirm } from './nxa-web-confirm-patch.mjs';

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

  const promptStyles = await fs.readFile(path.join(websiteRoot, 'demo', 'welcome-prompts.css'), 'utf8');
  // Keep the original path working for HTML cached before stylesheet versioning.
  await fs.appendFile(path.join(target, 'assets', 'app.css'), `\n${promptStyles}`);
  const stylesheet = await fs.readFile(path.join(target, 'assets', 'app.css'));
  const stylesheetVersion = createHash('sha256').update(stylesheet).digest('hex').slice(0, 16);
  const stylesheetName = `app.${stylesheetVersion}.css`;
  await fs.writeFile(path.join(target, 'assets', stylesheetName), stylesheet);

  let index = await fs.readFile(path.join(source, 'index.html'), 'utf8');
  index = index.replaceAll('/assets/', '/nxa-web/assets/');
  const stylesheetLink = 'href="/nxa-web/assets/app.css"';
  if (!index.includes(stylesheetLink)) {
    throw new Error('prepare-site: nxa Web stylesheet link not found');
  }
  index = index.replace(stylesheetLink, `href="/nxa-web/assets/${stylesheetName}"`);
  index = index.replace(
    '<script type="module" src="/nxa-web/assets/app.js"></script>',
    '<script src="/nxa-web/transport-shim.js?bridge=2"></script>\n  <script type="module" src="/nxa-web/assets/app.js"></script>',
  );
  let app = await fs.readFile(path.join(source, 'app.js'), 'utf8');
  app = app.replace(
    "if (desktopMode !== 'app' && 'serviceWorker' in navigator) {",
    'if (false) {',
  );
  app = patchNxaWebConfirm(app);
  await fs.writeFile(path.join(target, 'index.html'), index);
  await fs.writeFile(path.join(target, 'assets', 'app.js'), app);
  await fs.copyFile(
    path.join(websiteRoot, 'scripts', 'nxa-web-transport-shim.js'),
    path.join(target, 'transport-shim.js'),
  );
}

export function compressWebVmPackage(data) {
  return brotliCompressSync(data, {
    params: {
      [zlibConstants.BROTLI_PARAM_QUALITY]: 11,
      [zlibConstants.BROTLI_PARAM_SIZE_HINT]: data.length,
    },
  });
}

async function prepareWebVmAssets() {
  const bundled = path.join(websiteRoot, 'vendor', 'webvm');
  const local = path.join(repoRoot, 'dist', 'webvm');
  const dist = await exists(path.join(local, 'manifest.json')) ? local : bundled;
  const manifestPath = path.join(dist, 'manifest.json');
  const outConfig = path.join(publicRoot, 'webvm', 'config.json');
  const manifest = JSON.parse(await fs.readFile(manifestPath, 'utf8'));
  const assetDir = path.join(publicRoot, 'webvm-assets');
  const brotliDir = path.join(assetDir, 'br');
  await fs.rm(outConfig, { force: true });
  await fs.rm(assetDir, { recursive: true, force: true });
  await fs.mkdir(assetDir, { recursive: true });
  let packageData;
  if (dist === bundled) {
    const pkg = await downloadWebVmPackage(manifest.package.maxPackageBytes);
    if (!pkg) {
      console.warn('prepare-site: no WebVM package published yet; demo unavailable');
      return;
    }
    manifest.nxaVersion = pkg.version;
    manifest.package.bytes = pkg.data.length;
    manifest.package.sha256 = pkg.sha256;
    manifest.package.path = `nxa-i686-linux-musl-${pkg.sha256}`;
    packageData = pkg.data;
    await fs.writeFile(path.join(assetDir, manifest.package.path), pkg.data);
    console.log(`prepare-site: verified WebVM nxa ${pkg.version}`);
  } else {
    packageData = await fs.readFile(path.join(dist, 'nxa-i686-linux-musl'));
    const digest = createHash('sha256').update(packageData).digest('hex');
    manifest.package.bytes = packageData.length;
    manifest.package.sha256 = digest;
    manifest.package.path = `nxa-i686-linux-musl-${digest}`;
    await fs.writeFile(path.join(assetDir, manifest.package.path), packageData);
  }
  if (!packageData) {
    throw new Error('prepare-site: missing WebVM nxa package');
  }
  await fs.mkdir(brotliDir, { recursive: true });
  const compressed = compressWebVmPackage(packageData);
  await fs.writeFile(path.join(brotliDir, `${manifest.package.path}.br`), compressed);
  console.log(
    `prepare-site: staged WebVM package ${packageData.length} B (Brotli ${compressed.length} B)`,
  );
  await fs.writeFile(path.join(assetDir, 'manifest.json'), `${JSON.stringify(manifest, null, 2)}\n`);
  for (const name of ['nxa-webvm-bzImage', 'nxa-webvm-rootfs.cpio.gz']) {
    await fs.copyFile(path.join(dist, name), path.join(assetDir, name));
  }
  const v86Source = process.env.NXA_WEBVM_V86_DIR || path.join(bundled, 'v86');
  const firmwareSource = process.env.NXA_WEBVM_FIRMWARE_DIR || path.join(bundled, 'firmware');
  const v86Dir = path.join(publicRoot, 'webvm', 'v86');
  const firmwareDir = path.join(publicRoot, 'webvm', 'firmware');
  await fs.mkdir(v86Dir, { recursive: true });
  await fs.mkdir(firmwareDir, { recursive: true });
  for (const name of ['libv86.mjs', 'v86.wasm']) {
    await fs.copyFile(path.join(v86Source, 'build', name), path.join(v86Dir, name));
  }
  for (const name of ['seabios.bin', 'vgabios.bin']) {
    await fs.copyFile(path.join(firmwareSource, name), path.join(firmwareDir, name));
  }
  const config = {
    protocolVersion: 1,
    guestBuildId: manifest.guestBuildId,
    workspaceInstructions: await fs.readFile(path.join(websiteRoot, 'demo', 'workspace-instructions.md'), 'utf8'),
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
      url: `/webvm-assets/br/${manifest.package.path}.br`,
      fallbackUrl: `/webvm-assets/${manifest.package.path}`,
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

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await fs.mkdir(publicRoot, { recursive: true });
  await prepareModules();
  await prepareNxaWebShell();
  await prepareWebVmAssets();
  console.log('prepare-site: public assets ready');
}
