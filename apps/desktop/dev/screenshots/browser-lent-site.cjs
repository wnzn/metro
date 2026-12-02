// A local page with a Sign up button, for the native lent-tab check.
const http = require("node:http");
http.createServer((req, res) => {
  if (req.url !== "/signup") return res.writeHead(404).end();
  res.writeHead(200, { "Content-Type": "text/html; charset=utf-8", "Cache-Control": "no-store" });
  res.end(`<!doctype html><html lang="en"><meta charset="utf-8"><title>Signup page</title>
<h1>Welcome</h1><button onclick="document.querySelector('output').textContent='Signed up'">Sign up</button><output></output>`);
}).listen(38577, "127.0.0.1");
