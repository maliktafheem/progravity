// The one Node API a test uses (design.test.ts reads styles.css, which Vitest's CSS handling leaves empty).
// The UI has no @types/node, so this names just that function.
declare module 'node:fs' {
  export function readFileSync(path: string | URL, encoding: 'utf8'): string;
}
