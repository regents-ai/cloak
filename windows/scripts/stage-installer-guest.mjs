import { copyFile, mkdir } from "node:fs/promises";

const source = new URL("../../guest/build/amd64/", import.meta.url);
const destination = new URL("../src-tauri/target/installer-guest/", import.meta.url);

await mkdir(destination, { recursive: true });
for (const name of ["Image", "initrd.gz"]) {
  await copyFile(new URL(name, source), new URL(name, destination));
}
