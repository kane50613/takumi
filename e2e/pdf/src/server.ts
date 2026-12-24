import { createServer } from "node:http";
import { handle } from "./pdf.ts";

createServer(async (_request, response) => {
  const { headers, body } = await handle().then(async (rendered) => ({
    headers: Object.fromEntries(rendered.headers),
    body: Buffer.from(await rendered.arrayBuffer()),
  }));

  response.writeHead(200, headers).end(body);
}).listen(Number(process.env.PORT), "127.0.0.1");
