// Generates the property tables for the Kotlin port from the SDK itself (run from the repo root).
import { readFileSync, writeFileSync } from "node:fs";
import { EufyMega, MemorySessionStore, Device, SECURITY_PARAMS } from "file:///C:/Users/you/Documents/eufy-fix/node_modules/@mega-yfue/eufy-sdk/dist/index.js";
const [sessionFile, outFile] = process.argv.slice(2);
const saved = JSON.parse(readFileSync(sessionFile, "utf8"));
const store = new MemorySessionStore(); store.save(saved);
const eufy = new EufyMega({ email: "", password: "", countryCode: saved.countryCode, store });
const reg = eufy.registry;
const list = await reg.getDevices();
const models = {};
const nodeProps = {};
for (const d of list) {
  const rec = await reg.record(d.sn);
  const dev = Device.fromRecord(d.sn, rec);
  const specs = dev.properties.map((p) => ({ name: p.name, paramType: p.paramType, type: p.type, invert: !!p.invert,
    decode: !!p.decode, raw: !!p.raw, aliases: (p.readAliases ?? []).map((a) => ({ paramType: a.paramType, invert: !!a.invert })),
    enumValues: p.enumValues ?? null, writable: !!p.writable }));
  models[d.sn] = { model: d.model, codec: dev.codec, capabilities: dev.capabilities, specs, withheld: [...dev.withheld] };
  const props = {};
  for (const [k, v] of Object.entries(dev.getProperties())) if (!k.startsWith("unknown_")) props[k] = v.value;
  nodeProps[d.sn] = props;
}
const dict = {};
for (const [pt, def] of Object.entries(SECURITY_PARAMS)) dict[pt] = { name: def.name, type: def.type, encoding: def.encoding ?? null };
writeFileSync(outFile, JSON.stringify({ models, dict, nodeProps }, null, 1));
console.log("models", Object.keys(models).length, "dict", Object.keys(dict).length);
process.exit(0);
