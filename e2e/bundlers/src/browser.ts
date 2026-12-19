import { handle } from "./wasm-app";

const response = await handle();

console.log(`magic ${new Uint8Array(await response.arrayBuffer()).subarray(0, 4).toHex()}`);
