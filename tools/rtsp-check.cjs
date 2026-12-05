// Ask the server for the RTSP URL, then try an RTSP DESCRIBE via ffprobe. Never prints the URL.
const { execFile } = require("child_process");
(async () => {
  const sn = (process.env.S4_SN || "");
  const r = await (await fetch(`http://127.0.0.1:8080/api/devices/${sn}/rtsp-url`)).json();
  if (!r.url) return console.log("no RTSP URL reported (stream not published)");
  execFile("ffprobe", ["-v", "error", "-rtsp_transport", "tcp", "-timeout", "8000000", "-i", r.url, "-show_entries", "stream=codec_name", "-of", "csv=p=0"], { timeout: 20000 }, (e, out, err) => {
    const msg = (err || "").replace(/rtsp:\/\/\S+/g, "rtsp://***").trim();
    console.log(e ? `RTSP not serving: ${msg.split("\n").pop() || e.message}` : `RTSP STILL SERVING (${out.trim().split(/\s+/).join(", ")})`);
  });
})();
