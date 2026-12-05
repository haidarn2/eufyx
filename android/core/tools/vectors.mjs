import { p2pCodec as c, AccessUnitAssembler, parseVideoFrameHeader } from "file:///C:/Users/you/Documents/eufy-fix/node_modules/@mega-yfue/eufy-sdk/dist/index.js";
import { createECDH, createCipheriv } from "node:crypto";
const did = "ABCDEFG-123456-XYZAB", st = "T8030P0000000000";
const key = Buffer.from(c.p2pCommandEncryptionKey(st, did));
const out = {};
out.didBuf = c.p2pDidToBuffer(did).toString("hex");
out.level1Key = key.toString();
out.cmdHeader = c.buildCommandHeader(0x1234, 1350).toString("hex");
out.strPayload = c.buildStringCommandPayload("hello world", 3, key, 1).toString("hex");
out.intStrPayload = c.buildIntStringCommandPayload(5, 7, "acct", 6, key, 1).toString("hex");
out.pairPayload = c.buildStringPairCommandPayload("/zx/a.zxvideo", "acct", 6, key, 1).toString("hex");
out.voidPayload = c.buildVoidCommandPayload(255).toString("hex");
out.ack = c.buildAckPayload(c.P2PDataTypeHeader.VIDEO, 0xBEEF).toString("hex");
out.frameMsg = c.frameMessage(c.RequestMessageType.DATA, Buffer.from("0102", "hex")).toString("hex");
// ECIES with fixed keys
const peerPriv = Buffer.alloc(32, 7), ephPriv = Buffer.alloc(32, 9), iv = Buffer.alloc(16, 3);
const peer = createECDH("prime256v1"); peer.setPrivateKey(peerPriv);
const mediaKey = Buffer.from("00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff", "hex");
const env = c.eciesWrap(mediaKey, peer.getPublicKey(), { ephemeralPrivateKey: ephPriv, iv });
out.peerPriv = peerPriv.toString("hex"); out.envelope = env.toString("hex"); out.mediaKey = mediaKey.toString("hex");
out.unwrapped = c.eciesUnwrap(env, peerPriv.toString("hex"), { verifyHmac: true, pkcs7: true }).toString("hex");
// gateway info: [cipher id u16 LE][2 bytes][envelope 129]
const gw = Buffer.concat([Buffer.from([0x8b, 0, 0, 0]), env]);
out.gatewayInfo = gw.toString("hex");
out.level2 = c.deriveLevel2KeyFromGatewayInfo(gw, peerPriv.toString("hex"))?.toString("hex");
// A synthetic HB3 keyframe: header 22 + envelope 129 + tag 16 + nonce 12 + GCM(body)
const body = Buffer.from("00000001400c01ffff016000000300b0000003000003005dac0900000001aabbccdd", "hex");
const nonce = Buffer.alloc(12, 5);
const g = createCipheriv("aes-256-gcm", mediaKey, nonce); g.setAAD(Buffer.from("eufy security"));
const ct = Buffer.concat([g.update(body), g.final()]); const tag = g.getAuthTag();
const hdr = Buffer.alloc(22); hdr.writeUInt32LE(129 + 16 + 12 + ct.length, 0); hdr[4] = 1; hdr.writeUInt16LE(77, 6); hdr.writeInt16LE(2688, 10); hdr.writeInt16LE(3040, 12); hdr.writeUIntLE(1796355001846, 14, 6);
out.keyframe = Buffer.concat([hdr, env, tag, nonce, ct]).toString("hex"); out.keyframeBody = body.toString("hex");
// Assembler: a unit split into 2 pieces at chunk 16 (clear bodies), then a whole one
const mk = (len, seq, ts, key, b) => { const h = Buffer.alloc(22); h.writeUInt32LE(len, 0); h[4] = key; h.writeUInt16LE(seq, 6); h.writeUInt32LE(ts, 14); return Buffer.concat([h, b]); };
const p1 = mk(16, 9, 1000, 1, Buffer.from("00000001" + "65".repeat(12), "hex"));
const p2 = mk(5, 9, 1000, 1, Buffer.from("6666666666", "hex"));
const p3 = mk(6, 10, 1066, 0, Buffer.from("000001410000", "hex"));
const asm = new AccessUnitAssembler(undefined, 16);
const units = [p1, p2, p3].flatMap((p) => asm.push(p, (x) => x.subarray(22, 22 + parseVideoFrameHeader(x).payloadLength)));
out.pieces = [p1, p2, p3].map((p) => p.toString("hex"));
out.units = units.map((u) => ({ key: u.keyframe, data: u.data.toString("hex"), ts: u.sourceTimestamp }));
console.log(JSON.stringify(out, null, 1));
