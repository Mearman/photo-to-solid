// How desktop engines start so that they offer what they have of WebGPU.
import type { LaunchOptions } from '@playwright/test';

// WebGPU of a hosted Linux runner has only a software adapter, which Chromium uses under these flags alone.
const SOFTWARE = ['--enable-unsafe-webgpu', '--enable-features=Vulkan', '--use-vulkan=swiftshader', '--use-angle=swiftshader', '--enable-unsafe-swiftshader'];

/** The options of an engine. */
export function launch(engine: string): LaunchOptions {
  if (engine === 'chromium') {
    // The small headless program has no GPU process of its own, so the whole browser runs without a window.
    return { channel: 'chromium', args: process.platform === 'linux' ? SOFTWARE : ['--enable-unsafe-webgpu'] };
  }
  return engine === 'firefox' ? { firefoxUserPrefs: { 'dom.webgpu.enabled': true, 'dom.webgpu.workers.enabled': true } } : {};
}
