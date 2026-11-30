// Local WebKit pages report the viewport itself, not the host view's bounds.
const http = require("node:http");
const loads = new Map();

http.createServer((req, res) => {
  if (req.url === "/agent") {
    res.writeHead(200, { "Content-Type": "text/html; charset=utf-8", "Cache-Control": "no-store" });
    return res.end(`<!doctype html><html lang="en"><meta charset="utf-8"><title>Local agent fixture</title>
<h1>Local agent fixture</h1><label>Fixture code <input autocomplete="one-time-code" value="not-a-secret"></label>
<button onclick="document.querySelector('output').textContent='Counted once'">Count</button><output></output>`);
  }
  if (!/^\/(light|dark)\/(first|second)$/.test(req.url)) return res.writeHead(404).end();
  const load = (loads.get(req.url) ?? 0) + 1;
  loads.set(req.url, load);
  res.writeHead(200, { "Content-Type": "text/html; charset=utf-8", "Cache-Control": "no-store" });
  res.end(`<!doctype html><html lang="en"><meta charset="utf-8">
<title>Local viewport fixture</title><h1>Local viewport fixture</h1>
<script>
  const report = () => window.nsh?.postMessage(innerWidth + '×' + innerHeight + ' load=${load}');
  addEventListener('resize', report);
  setInterval(report, 200);
  report();
</script></html>`);
}).listen(38576, "127.0.0.1");
