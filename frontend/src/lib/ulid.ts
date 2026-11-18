// Crockford base32, as ULIDs use: no I, L, O or U.
const ALPHABET = '0123456789ABCDEFGHJKMNPQRSTVWXYZ'

// newUlid makes a task id on the device, so a task created offline already
// has the id it will keep on the server, and retrying its create is safe.
export function newUlid(now = Date.now()): string {
  let time = ''
  let t = now
  for (let i = 0; i < 10; i++) {
    time = ALPHABET[t % 32] + time
    t = Math.floor(t / 32)
  }
  const random = crypto.getRandomValues(new Uint8Array(16))
  let rest = ''
  for (let i = 0; i < 16; i++) rest += ALPHABET[random[i] % 32]
  return time + rest
}
