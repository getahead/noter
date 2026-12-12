import { createConnection } from "node:net";
import { createInterface } from "node:readline";

export function openExternalSocket(path: string) {
  const socket = createConnection(path);
  const stream = createInterface({ input: socket });
  const lines = stream[Symbol.asyncIterator]();
  let id = 0;
  let error: Error | undefined;
  socket.on("error", (e) => { error = e; });
  return {
    async send(method: string, params: unknown): Promise<{ result?: unknown; error?: unknown } | null> {
      if (!socket.destroyed && !socket.readableEnded) socket.write(JSON.stringify({ jsonrpc: "2.0", id: ++id, method, params }) + "\n");
      const next = await lines.next();
      if (error) throw error;
      return next.done ? null : JSON.parse(next.value);
    },
    close() {
      stream.close();
      socket.destroy();
    },
  };
}
