// Optional asset maintenance. Building Link itself needs neither Node nor
// librsvg. Keep the white, rounded ground separate from the terminal theme.
// The mark occupies 1.24 of a 1.6 em tile, preserving its intrinsic aspect.
const { readFileSync, writeFileSync } = require("node:fs");
const { join } = require("node:path");
const { execFileSync } = require("node:child_process");
const directory = join(__dirname, "..", "src", "library", "art");
const marks = JSON.parse(readFileSync(join(directory, "marks.json"), "utf8"));
const tiles = {};
for (const [id, source] of Object.entries(marks)) {
  if (!/^[a-z0-9]+$/.test(id) || !/^iVBORw0KGgo[A-Za-z0-9+/]+=*$/.test(source))
    throw Error("Invalid bundled PNG");
  const frame =
    '<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="48" height="48"><rect width="48" height="48" rx="9" fill="#fff"/><image x="5.4" y="5.4" width="37.2" height="37.2" preserveAspectRatio="xMidYMid meet" xlink:href="data:image/png;base64,' +
    source +
    '"/></svg>';
  const image = execFileSync("rsvg-convert", ["--format=png"], {
    input: frame,
  });
  if (
    image.length < 230 ||
    image.readUInt32BE(16) !== 48 ||
    image.readUInt32BE(20) !== 48
  )
    throw Error("Missing tile " + id);
  tiles[id] = image.toString("base64");
}
writeFileSync(
  join(directory, "terminal.json"),
  JSON.stringify(tiles, null, 2) + "\n",
);
