import { existsSync } from "node:fs";
import { resolve } from "node:path";

/**
 * TLS files for running the server on a real certificate (local development).
 *
 * Paths come from TLS_CERT_FILE / TLS_KEY_FILE, or default to `certs/cert.pem` and
 * `certs/key.pem` in the server's working directory. `certs` is usually a symlink to a
 * shared certificate directory, so a renewed certificate is picked up on the next start.
 *
 * Returns undefined (plain HTTP) when neither file exists. Throws when only one exists,
 * because a half-configured setup would otherwise silently fall back to HTTP.
 */
export function loadTlsOptions(): { cert: ReturnType<typeof Bun.file>; key: ReturnType<typeof Bun.file> } | undefined {
  const certPath = resolve(process.env.TLS_CERT_FILE ?? "certs/cert.pem");
  const keyPath = resolve(process.env.TLS_KEY_FILE ?? "certs/key.pem");
  const hasCert = existsSync(certPath);
  const hasKey = existsSync(keyPath);

  if (!hasCert && !hasKey) {
    if (process.env.TLS_CERT_FILE || process.env.TLS_KEY_FILE) {
      throw new Error(`TLS is configured but the files do not exist: ${certPath}, ${keyPath}`);
    }
    return undefined;
  }
  if (!hasCert || !hasKey) {
    throw new Error(`TLS needs both files, missing: ${hasCert ? keyPath : certPath}`);
  }

  return { cert: Bun.file(certPath), key: Bun.file(keyPath) };
}
