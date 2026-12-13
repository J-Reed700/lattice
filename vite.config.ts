import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'
import { createReadStream, cpSync, mkdirSync, statSync } from 'node:fs'
import path from 'path'
import type { Plugin } from 'vite'

const excalidrawAssets = path.resolve(
  import.meta.dirname,
  'node_modules/@excalidraw/excalidraw/dist/prod',
)

/**
 * Excalidraw's runtime font loader expects its stylesheet and `fonts/` tree to
 * keep their original relative paths. Serve those assets in development and
 * copy them beside every production renderer build so the local-first editor
 * never falls back to its public CDN. The editor injects this stylesheet only
 * when Canvas opens, avoiding a second Vite-hashed copy of the font family.
 */
function packagedExcalidrawFonts(): Plugin {
  return {
    name: 'lattice-packaged-excalidraw-fonts',
    configureServer(server) {
      server.middlewares.use('/excalidraw-assets', (request, response, next) => {
        let relativePath: string
        try {
          relativePath = decodeURIComponent(request.url?.split('?')[0] ?? '').replace(/^\/+/, '')
        } catch {
          response.statusCode = 400
          response.end('Invalid font path')
          return
        }

        const filePath = path.resolve(excalidrawAssets, relativePath)
        const supportedAsset = relativePath === 'index.css'
          || (relativePath.startsWith(`fonts${path.sep}`) && relativePath.endsWith('.woff2'))
          || (relativePath.startsWith('fonts/') && relativePath.endsWith('.woff2'))
        if (!supportedAsset || !filePath.startsWith(`${excalidrawAssets}${path.sep}`)) {
          response.statusCode = 403
          response.end('Invalid font path')
          return
        }

        try {
          if (!statSync(filePath).isFile()) {
            next()
            return
          }
          response.setHeader('Content-Type', relativePath === 'index.css' ? 'text/css; charset=utf-8' : 'font/woff2')
          response.setHeader('Cache-Control', 'public, max-age=31536000, immutable')
          createReadStream(filePath).pipe(response)
        } catch {
          next()
        }
      })
    },
    writeBundle(outputOptions) {
      const outputDirectory = path.resolve(outputOptions.dir ?? 'dist')
      const destination = path.join(outputDirectory, 'excalidraw-assets')
      mkdirSync(destination, { recursive: true })
      cpSync(path.join(excalidrawAssets, 'index.css'), path.join(destination, 'index.css'))
      cpSync(path.join(excalidrawAssets, 'fonts'), path.join(destination, 'fonts'), {
        recursive: true,
      })
    },
  }
}

export default defineConfig({
  plugins: [react(), packagedExcalidrawFonts()],
  clearScreen: false,
  server: {
    port: 5173,
    strictPort: true,
    host: true,
    watch: {
      ignored: [
        '**/.claude/**',
        '**/.worktrees/**',
        '**/.tmp-pr/**',
        '**/crates/**',
        '**/docs/**',
        '**/evals/**',
        '**/e2e-results/**',
        '**/target/**',
      ],
    },
    hmr: {
      protocol: 'ws',
      host: 'localhost',
      port: 5173
    }
  },
  envPrefix: ['VITE_', 'TAURI_'],
  resolve: {
    alias: {
      '@': path.resolve(import.meta.dirname, './src'),
      // Keep PDF.js API + worker on the exact same package instance/version.
      // react-pdf currently depends on its own pdfjs-dist copy.
      'pdfjs-dist': path.resolve(import.meta.dirname, './node_modules/react-pdf/node_modules/pdfjs-dist'),
    },
  },
  build: {
    target: 'esnext',
    manifest: true,
    outDir: 'dist',
    emptyOutDir: true,
    rolldownOptions: {
      output: {
        // Vite 8 uses Rolldown. Native `codeSplitting.groups` with explicit
        // priorities keeps `react-vendor` acyclic (preventing other vendor
        // chunks from capturing `react`) and keeps heavyweight lazy libraries
        // isolated from the initial route.
        //
        // lucide-react, date-fns, cmdk, framer-motion, @radix-ui/*, pdfjs-dist,
        // and @tauri-apps/* intentionally stay unassigned so each lands beside
        // the lazy route or feature that imports it instead of loading at boot.
        codeSplitting: {
          groups: [
            {
              name: 'react-vendor',
              test: /[\\/]node_modules[\\/](react|react-dom|scheduler|zustand|use-sync-external-store)[\\/]/,
              priority: 40,
            },
            {
              name: 'router-vendor',
              test: /[\\/]node_modules[\\/]react-router[\\/]/,
              priority: 30,
            },
            {
              name: 'query-vendor',
              test: /[\\/]node_modules[\\/]@tanstack[\\/]react-query[\\/]/,
              priority: 30,
            },
            // Keep @floating-ui/* isolated so @tiptap/extension-bubble-menu
            // cannot pull it into tiptap-extensions and drag TipTap onto the
            // initial route via Radix Tooltip/Popover.
            {
              name: 'floating-ui',
              test: /[\\/]node_modules[\\/]@floating-ui[\\/]/,
              priority: 25,
            },
            {
              name: 'tiptap-pm',
              test: /[\\/]node_modules[\\/](@tiptap[\\/]pm|prosemirror-)/,
              priority: 20,
            },
            {
              name: 'tiptap-extensions',
              test: /[\\/]node_modules[\\/](@tiptap[\\/]extension-|tiptap-markdown[\\/])/,
              priority: 20,
            },
            {
              name: 'tiptap-react',
              test: /[\\/]node_modules[\\/]@tiptap[\\/]react[\\/]/,
              priority: 20,
            },
            {
              name: 'tiptap-core',
              test: /[\\/]node_modules[\\/]@tiptap[\\/]/,
              priority: 15,
            },
            {
              name: 'syntax-languages',
              test: /[\\/]node_modules[\\/](lowlight|highlight\.js)[\\/]/,
              priority: 20,
            },
            {
              name: 'docx-renderer',
              test: /[\\/]node_modules[\\/]mammoth[\\/]/,
              priority: 20,
            },
            {
              name: 'sanitizer',
              test: /[\\/]node_modules[\\/]dompurify[\\/]/,
              priority: 20,
            },
            {
              name: 'virtualization',
              test: /[\\/]node_modules[\\/]@tanstack[\\/]react-virtual[\\/]/,
              priority: 20,
            },
          ],
        },
      },
    },
    chunkSizeWarningLimit: 500,
  },
})
