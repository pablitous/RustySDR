// Número de versión de RustySDR. Vive en un solo lugar: [workspace.package] de Cargo.toml.
//   node version.mjs           lo muestra
//   node version.mjs parche    0.1.0 → 0.1.1 (arreglos)
//   node version.mjs menor     0.1.1 → 0.2.0 (funciones nuevas)
//   node version.mjs mayor     0.2.0 → 1.0.0
// Al subirlo hace un commit. Al llegar ese commit a main, GitHub arma y publica la versión.
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";
import { fileURLToPath } from "node:url";

process.chdir(dirname(fileURLToPath(import.meta.url)));

const fail = (message) => {
  console.error(message);
  process.exit(1);
};
const run = (program, ...args) => execFileSync(program, args, { encoding: "utf8", stdio: ["ignore", "pipe", "inherit"] });
// Sin los avisos de fin de línea que da Git en Windows.
const git = (...args) => run("git", "-c", "core.safecrlf=false", ...args);

const FILES = ["Cargo.toml", "Cargo.lock"];
const toml = readFileSync("Cargo.toml", "utf8");
const found = toml.match(/(\[workspace\.package\]\r?\nversion = ")(\d+)\.(\d+)\.(\d+)"/);
if (!found) fail("No encuentro la versión en Cargo.toml.");
const [major, minor, patch] = found.slice(2).map(Number);
const current = `${major}.${minor}.${patch}`;

const step = process.argv[2];
if (!step) {
  console.log(current);
  process.exit(0);
}
const next = {
  parche: `${major}.${minor}.${patch + 1}`,
  menor: `${major}.${minor + 1}.0`,
  mayor: `${major + 1}.0.0`,
}[step];
if (!next) fail("Uso: node version.mjs [parche | menor | mayor]");
if (git("status", "--porcelain", "--", ...FILES)) {
  fail("Cargo.toml o Cargo.lock tienen cambios sin guardar: hacé primero ese commit.");
}

writeFileSync("Cargo.toml", toml.replace(found[0], `${found[1]}${next}"`));
try {
  run("cargo", "update", "--workspace", "--offline", "--quiet");
  git("commit", "--quiet", "-m", `Versión ${next}`, "--", ...FILES);
} catch {
  git("checkout", "HEAD", "--", ...FILES);
  fail("No se pudo subir la versión; quedó como estaba.");
}
console.log(`${current} → ${next}. Falta subirlo: git push`);
