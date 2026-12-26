// The address of a gateway as the user types it. The core has the last word about it; here
// it is told while they are typing.

function parsed(address: string): URL | null {
  try {
    return new URL(address.trim());
  } catch {
    return null;
  }
}

// Any http or https address will do, in whatever network the gateway is.
export function isGatewayAddress(address: string): boolean {
  const scheme = parsed(address)?.protocol;
  return scheme === 'http:' || scheme === 'https:';
}

// Whether others on the way could read the API key that is sent there. Over plain http
// only what stays on this computer is safe from that.
export function showsKeyToOthers(address: string): boolean {
  const url = parsed(address);
  return url?.protocol === 'http:' && !isThisComputer(url.hostname);
}

function isThisComputer(host: string): boolean {
  return host === 'localhost' || host === '[::1]' || /^127(\.\d{1,3}){3}$/.test(host);
}

// Whether what was given to one address is given to the other as well. The core asks the
// same before it keeps the API key of a gateway whose address is changed.
export function isSameGateway(one: string, other: string): boolean {
  const origin = parsed(one)?.origin;
  return origin !== undefined && origin === parsed(other)?.origin;
}

// What to call a gateway that was given no name.
export function gatewayHost(address: string): string {
  return parsed(address)?.host ?? '';
}
