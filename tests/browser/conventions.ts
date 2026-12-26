// What "Verification Conventions" in PLAN.md says about WebGPU.

/** Whether an engine must expose an adapter: Chromium on `linux-ci`, with its software one, and on `mac-local`. */
export function requiresAdapter(engine: string): boolean {
  const environment = process.env.PHOTO_TO_SOLID_ENVIRONMENT ?? (process.platform === 'darwin' ? 'mac-local' : 'linux-ci');
  return engine === 'chromium' && ['linux-ci', 'mac-local'].includes(environment);
}
