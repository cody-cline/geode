/**
 * What somebody typed as the address of a device on their network, or null when
 * it is not one. An address and a port and never a name, because a name can
 * lead somewhere else tomorrow.
 */
export function homeAddress(typed: string): string | null {
  const text = typed.trim();
  const [, ip, port] = text.match(/^([\d.]+|\[[\da-f:]+\]):(\d{1,5})$/i) ?? [];
  if (!ip || Number(port) < 1 || Number(port) > 65535) return null;
  if (ip.startsWith("[")) return text;
  const parts = ip.split(".");
  const fits = parts.length === 4 && parts.every((n) => /^(0|[1-9]\d{0,2})$/.test(n) && Number(n) < 256);
  return fits ? text : null;
}
