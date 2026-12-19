import worker from "./worker-documents";

const response = await worker.fetch();

console.log(`magic ${new Uint8Array(await response.arrayBuffer()).subarray(0, 4).toHex()}`);
