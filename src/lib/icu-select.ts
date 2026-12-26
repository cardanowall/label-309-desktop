// The keys of an ICU `select` cannot contain hyphens, and the core's codes do:
// `content-mismatch` becomes `contentMismatch`.
export function toIcuSelectKey(token: string): string {
  return token.replace(/-([a-z])/g, (_, ch: string) => ch.toUpperCase());
}
