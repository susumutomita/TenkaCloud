import { createServer } from 'node:http';
import { createHash, randomUUID } from 'node:crypto';

const seed = process.env.FLAG_SEED || randomUUID();
const receipt = 'TC{' + createHash('sha256').update(seed).digest('hex').slice(0, 24) + '}';
createServer((req, res) => {
  res.setHeader('Content-Type', 'text/html; charset=utf-8');
  res.setHeader('Cache-Control', 'no-store');
  if (req.method === 'GET' && req.url === '/healthz') return res.end('ok');
  if (req.method === 'GET' && req.url === '/') {
    return res.end('<h1>Tenka Café</h1><form method="post" action="/coffee"><button>Redeem a coffee / コーヒーを受け取る</button></form>');
  }
  if (req.method === 'POST' && req.url === '/coffee') {
    return res.end('<h1>Receipt / レシート</h1><code>' + receipt + '</code>');
  }
  res.writeHead(404).end();
}).listen(8080);
createServer(async (req, res) => {
  if (req.method !== 'POST' || req.url !== '/verify') return res.writeHead(404).end();
  let body = '';
  try {
    for await (const chunk of req) {
      body += chunk;
      if (body.length > 8192) return res.writeHead(413).end();
    }
    const correct = JSON.parse(body).submission === receipt;
    res.writeHead(200, {'Content-Type': 'application/json'}).end(JSON.stringify({correct}));
  } catch {
    res.writeHead(400).end();
  }
}).listen(8081);
