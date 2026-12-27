// Runs upstream WebSfM on a folder of photos in Chromium, through the page that its own benchmark uses, and writes the poses, the fused cloud, and a mesh.
//
// node upstream.mjs <checkout> <commit> <photos> <output>

import { spawn } from 'node:child_process'
import { createHash } from 'node:crypto'
import { readFile, readdir, writeFile } from 'node:fs/promises'
import { createRequire } from 'node:module'
import { join } from 'node:path'

const [checkout, commit, photos, output] = process.argv.slice(2)
const { chromium } = createRequire(import.meta.url)('playwright')
const port = 4170 + (process.pid % 1000)
const base = `http://127.0.0.1:${port}`

// At its default quarter size and with two agreeing views, a twentieth of upstream's points lie farther from the scene than the tolerance for surfaces. At full size, with these settings, they lie within it.
const settings = {
  detect: {},
  match: {},
  // The rendered photos have no lens error, and their focal length is their width, which upstream assumes.
  sparse: { refineIntrinsics: 'none', rollingShutter: 'off' },
  depth: { quality: 'ultra', minConsistent: 3 },
  dense: { auto: false, minViews: 4, maxCost: 0.4 },
}

const server = spawn(process.execPath, ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', String(port), '--strictPort'], {
  cwd: checkout,
  stdio: 'ignore',
})
const browser = await chromium.launch()
try {
  for (let tries = 0; ; tries++) {
    const answer = await fetch(`${base}/tests/bench/bench.html`).catch(() => null)
    if (answer?.ok) break
    if (tries > 240) throw new Error('the development server of upstream does not answer')
    await new Promise((resolve) => setTimeout(resolve, 500))
  }
  const names = (await readdir(photos)).filter((name) => name.endsWith('.png')).sort()
  const digests = {}
  const page = await browser.newPage()
  page.on('pageerror', (error) => console.error(String(error)))
  for (const name of names) {
    const body = await readFile(join(photos, name))
    digests[name] = createHash('sha256').update(body).digest('hex')
    await page.route(`**/photos/${name}`, (route) => route.fulfill({ body, contentType: 'image/png' }))
  }
  await page.goto(`${base}/tests/bench/bench.html`)
  await page.waitForFunction(() => window.benchReady === true, null, { timeout: 300_000 })
  page.setDefaultTimeout(0)
  const found = await page.evaluate(
    async ({ names, settings }) => {
      const bench = window.bench
      await bench.start({ name: 'reference', sceneType: 'object' })
      await bench.addImages(names.map((name) => ({ url: `/photos/${name}`, name })))
      await bench.detect(settings.detect)
      await bench.match(settings.match)
      const sparse = await bench.reconstruct(settings.sparse)
      await bench.depth(settings.depth)
      await bench.dense(settings.dense)
      const { useReconstructionStore } = await import('/src/stores/useReconstructionStore.js')
      const { cloudToPlyParts, meshToPlyParts } = await import('/src/core/products/exporters.js')
      const cloud = useReconstructionStore().mainDenseCloud
      const text = async (parts) => {
        const bytes = new Uint8Array(await new Blob([...parts]).arrayBuffer())
        let all = ''
        for (let at = 0; at < bytes.length; at += 0x8000) all += String.fromCharCode.apply(null, bytes.subarray(at, at + 0x8000))
        return btoa(all)
      }
      // Triangles between the first points: what they mean is of no matter, only that they come back as they were.
      const count = 300
      const mesh = { pos: cloud.pos.slice(0, 3 * count), col: cloud.col.slice(0, 3 * count), idx: Uint32Array.from({ length: 3 * (count - 2) }, (_, at) => Math.floor(at / 3) + (at % 3)) }
      return { model: sparse.model, cloud: await text(cloudToPlyParts(cloud)), mesh: await text(meshToPlyParts(mesh)) }
    },
    { names, settings },
  )
  const views = Object.entries(found.model).sort(([one], [two]) => (one < two ? -1 : 1))
  const reference = {
    upstream: commit,
    settings,
    photos: digests,
    views: views.map(([name, { R, t, K }]) => ({ name, rotation: R, translation: t, focal: K.fx, centre: [K.cx, K.cy] })),
  }
  await writeFile(join(output, 'reference.json'), `${JSON.stringify(reference, null, 1)}\n`)
  await writeFile(join(output, 'cloud.ply'), Buffer.from(found.cloud, 'base64'))
  await writeFile(join(output, 'mesh.ply'), Buffer.from(found.mesh, 'base64'))
} finally {
  await browser.close()
  server.kill()
}
