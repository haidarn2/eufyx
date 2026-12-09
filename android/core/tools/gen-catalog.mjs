// Property specs for eufy models this account doesn't have, from the SDK's own resolver (run from the repo root):
//   node android/core/tools/gen-catalog.mjs <out.json>
// gen-props.mjs resolves the account's real device records; this resolves a made-up record per model instead, so
// the tables can cover models nobody here owns. A made-up record carries only what is known about the product:
// its model code, its eufy DeviceType (only where the SDK names the type after the model, or its own comments tie
// them), whether it usually hangs off a HomeBase, and the params that prove a capability the SDK grants on evidence
// (battery 1101, spotlight 1400, pan/tilt presets 6090, microphone/speaker 1240/1241, HomeBase link 1141). The
// resolver does the rest. Without eufy's thing description (a cloud record has one) fewer settings specs come out
// than for a real record; params without a spec are still named from the dictionary. Output: gen-kt.cjs's input.
import { writeFileSync } from "node:fs";
import { Device, SECURITY_PARAMS } from "../../../node_modules/@mega-yfue/eufy-sdk/dist/index.js";

const [outFile] = process.argv.slice(2);

// [model, DeviceType or null, "hb" (usually on a HomeBase) | "own" (its own station), evidence…]
// battery: runs on a battery. light: has a spotlight. ptz: pans and tilts (where its DeviceType doesn't already say
// so: the SDK's PT_DEVICE_TYPES covers 31, 35, 47, 48, 10009 and a few more).
const CATALOG = [
  // HomeBases (stations). The cameras on them ride the station's P2P session.
  ["T8001", 0, "own"], ["T8002", 0, "own"], ["T8010", 0, "own"], ["T8025", 28, "own"], ["T9000", 27, "own"],
  // eufyCam family: battery cameras on a HomeBase.
  ["T8111", 1, "hb", "battery"], ["T8112", 4, "hb", "battery"], ["T8113", 8, "hb", "battery"],
  ["T8114", 9, "hb", "battery"], ["T8140", 14, "hb", "battery"], ["T8142", 15, "hb", "battery"],
  ["T8144", null, "hb", "battery"], ["T8161", 23, "hb", "battery"], ["T8162", 26, "hb", "battery", "light"],
  ["T817L", null, "hb", "battery"], ["T8174", null, "hb", "battery"],
  // SoloCams: battery cameras, usually on their own.
  ["T8122", 60, "own", "battery", "light"], ["T8123", 61, "own", "battery", "light"], ["T8124", 62, "own", "battery", "light"],
  ["T8130", 32, "own", "battery"], ["T8131", 33, "own", "battery"], ["T8134", null, "own", "battery"],
  ["T8170", 48, "own", "battery"], ["T8171", 88, "own", "battery", "ptz"], ["T8173", 98, "own", "battery"],
  ["T8180", null, "own", "battery"], ["T8B00", 64, "own", "battery"], ["T8150", null, "own", "battery"],
  ["T8151", null, "own", "battery"],
  // Indoor cameras (mains).
  ["T8400", 30, "own"], ["T8401", 34, "own"], ["T8410", 31, "own"], ["T8411", 35, "own"], ["T8414", 100, "own"],
  ["T8416", 104, "own", "ptz"], ["T8417", 105, "own", "ptz"], ["T8419", 10009, "own"], ["T8W11", 10006, "own", "ptz"],
  // Outdoor, floodlight, wall-light and garage cameras (mains).
  ["T8441", 44, "own"], ["T8442", 45, "own"],
  ["T8420", 3, "own", "light"], ["T8422", 37, "own", "light"], ["T8423", 38, "own", "light", "ptz"],
  ["T8424", 39, "own", "light"], ["T8425", 47, "own", "light"], ["T8426", 87, "own", "light"],
  ["T84A1", 151, "own", "light"], ["T86C1", 298, "own", "light"], ["T81A0", 10005, "own", "battery", "light"],
  ["T8452", 132, "own"], ["T8453", 133, "own"],
  // Video doorbells.
  ["T8200", 5, "own"], ["T8201", 5, "own"], ["T8202", 5, "own"], ["T8203", null, "own"],
  ["T8210", 7, "hb", "battery"], ["T8213", 91, "hb", "battery"], ["T8214", 94, "own", "battery"],
  ["T8220", null, "hb", "battery"], ["T8221", null, "hb", "battery"], ["T8222", null, "hb", "battery"],
  ["T8223", 96, "own", "battery"], ["T8224", 95, "own", "battery"],
];

const EVIDENCE = { battery: [1101], light: [1400], ptz: [6090] };
// Made up, and only its shape matters: the resolver reads "on a HomeBase 3" from it.
const HOMEBASE_SN = "T8030P0000000000";

const models = {};
for (const [model, deviceType, where, ...has] of CATALOG) {
  const station = deviceType !== null && [0, 18, 25, 27, 28].includes(deviceType);
  const params = {};
  // Every camera has a microphone and speaker; one on a HomeBase reports its link to it.
  if (!station) for (const p of [1240, 1241, ...(where === "hb" ? [1141] : [])]) params[p] = "0";
  for (const h of has) for (const p of EVIDENCE[h]) params[p] = "0";
  const rec = { model, params, ...(deviceType !== null ? { deviceType } : {}), ...(where === "hb" ? { parentSn: HOMEBASE_SN } : {}) };
  const dev = Device.fromRecord(model + "P0000000000", rec);
  const specs = dev.properties.map((p) => ({ name: p.name, paramType: p.paramType, type: p.type, invert: !!p.invert,
    decode: !!p.decode, raw: !!p.raw, aliases: (p.readAliases ?? []).map((a) => ({ paramType: a.paramType, invert: !!a.invert })),
    writable: !!p.writable }));
  models[model] = { model, codec: dev.codec, capabilities: dev.capabilities, specs, withheld: [...dev.withheld] };
}
const dict = {};
for (const [pt, def] of Object.entries(SECURITY_PARAMS)) dict[pt] = { name: def.name, type: def.type, encoding: def.encoding ?? null };
writeFileSync(outFile, JSON.stringify({ models, dict }, null, 1));
console.log("models", Object.keys(models).length, "dict", Object.keys(dict).length);
console.log("pan/tilt:", Object.values(models).filter((m) => m.capabilities.includes("ptz")).map((m) => m.model).join(" "));
