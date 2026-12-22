// The platform's root and the Telo checkout under it, which the scripts read built packages and keys from.

import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
export const TELO = join(ROOT, "telo");
