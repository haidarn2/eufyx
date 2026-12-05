const fs = require("fs");
const [inFile, outFile] = process.argv.slice(2);
const j = JSON.parse(fs.readFileSync(inFile));
const DECODE = { nightVision: "NIGHT_VISION", charging: "CHARGING", powerSource: "POWER_SOURCE", locked: "LOCKED", loiteringDetection: "RADAR_WD" };
const T = { bool: "BOOL", number: "NUMBER", enum: "NUMBER", string: "STRING" };
const q = (s) => JSON.stringify(s);
const byModel = {};
for (const m of Object.values(j.models)) byModel[m.model] ??= m;
let out = `package dev.eufyfix.core.direct

// GENERATED from @mega-yfue/eufy-sdk 0.6.0 (Apache-2.0): SECURITY_PARAMS and, per model, the property specs its
// capability resolver produces for this account's devices (Device.fromRecord(...).properties / .withheld).
// Regenerate with the scripts noted in PROTOCOL.md rather than editing by hand.

internal object ParamTables {
    /** param id → (name, type, json-encoded) from SECURITY_PARAMS. */
    val dictionary: Map<Int, ParamDef> = mapOf(
`;
for (const [pt, d] of Object.entries(j.dict)) out += `        ${pt} to ParamDef(${q(d.name)}, ParamType.${T[d.type] ?? "STRING"}, ${d.encoding ? q(d.encoding) : "null"}),\n`;
out += `    )\n\n    /** Per model: the capability property specs (name, param, type, inversion, read aliases, decoder). */\n    val models: Map<String, ModelSpecs> = mapOf(\n`;
for (const [model, m] of Object.entries(byModel)) {
  out += `        ${q(model)} to ModelSpecs(\n            codec = ${q(m.codec)},\n            capabilities = setOf(${m.capabilities.map(q).join(", ")}),\n            withheld = setOf(${m.withheld.join(", ")}),\n            specs = listOf(\n`;
  for (const s of m.specs) {
    const aliases = s.aliases.length ? `listOf(${s.aliases.map((a) => `Alias(${a.paramType}, ${a.invert})`).join(", ")})` : "emptyList()";
    out += `                PropSpec(${q(s.name)}, ${s.paramType}, ParamType.${T[s.type] ?? "STRING"}, invert = ${s.invert}, aliases = ${aliases}, decode = ${s.decode ? "Decode." + (DECODE[s.name] ?? "NONE") : "Decode.NONE"}, raw = ${s.raw}, writable = ${s.writable}),\n`;
  }
  out += `            ),\n        ),\n`;
}
out += `    )\n}\n`;
fs.writeFileSync(outFile, out);
console.log("written", Object.keys(byModel));
