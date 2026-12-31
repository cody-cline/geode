/**
 * Where a server is, which its id says: `survival` is on this computer, and
 * `survival@<host>` on one of the hosts in Settings. `src-tauri/src/hosts.rs`
 * gives the ones there that name. No id of a server's own has an `@` in it, so
 * a screen can hand on whichever it was given and `api.ts` sends it to the right
 * place.
 */
export function placeOf(id: string): { host: string | null; id: string } {
  const at = id.indexOf("@");
  return at < 0 ? { host: null, id } : { host: id.slice(at + 1), id: id.slice(0, at) };
}

/** The same for a job, which is `what:server` or `what:server:more`. */
export function placeOfJob(job: string): { host: string | null; id: string } {
  const [what, server = "", ...more] = job.split(":");
  const { host, id } = placeOf(server);
  return host === null ? { host, id: job } : { host, id: [what, id, ...more].join(":") };
}
