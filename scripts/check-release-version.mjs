import { readFileSync } from "node:fs";
const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");
// The version lives in the [package] table of Cargo.toml; the browser companion versions separately.
const cargoVersion = read("Cargo.toml").split(/^\[/m)[1]?.match(/^version\s*=\s*"([^"]+)"/m)?.[1];
if (!cargoVersion || !/^\d+\.\d+\.\d+/.test(cargoVersion)) {
  throw new Error(`Cargo.toml has no valid package version (found ${cargoVersion}).`);
}
if (process.env.GITHUB_REF_TYPE === "tag" && process.env.GITHUB_REF_NAME !== `v${cargoVersion}`) {
  throw new Error(`Release tag must be v${cargoVersion}; received ${process.env.GITHUB_REF_NAME}`);
}
console.log(`NextCue ${cargoVersion}: the package version and release tag are consistent.`);
