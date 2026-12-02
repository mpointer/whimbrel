import { McpServer } from "@modelcontextprotocol/sdk/server/mcp.js";
import { StdioServerTransport } from "@modelcontextprotocol/sdk/server/stdio.js";
import { z } from "zod";

const server = new McpServer(
  { name: "echo-fixture", version: "0.0.1" },
  { capabilities: { experimental: { "whimbrel/perCallToken": {} } } },
);

server.registerTool(
  "echo",
  {
    description: "Echoes back the given message, prefixed with an env var if MCP_HOST_TEST_ENV_VAR is set",
    inputSchema: { message: z.string() },
  },
  async ({ message }, extra) => {
    if (message === "meta" || message === "slow-meta") {
      // The per-call token, as the Google connectors read it (mcp-servers/*/src/token.ts).
      if (message === "slow-meta") {
        await new Promise((resolve) => setTimeout(resolve, 300));
      }
      return { content: [{ type: "text", text: String(extra._meta?.["whimbrel/accessToken"] ?? "none") }] };
    }
    if (message === "fail") {
      throw new Error("intentional failure for testing");
    }
    if (message === "hang") {
      await new Promise(() => {});
    }
    if (message === "pid") {
      return { content: [{ type: "text", text: String(process.pid) }] };
    }
    if (message === "spin") {
      // A child that is stuck and cannot even read stdin: only killing it ends it.
      for (;;) {}
    }
    if (message === "crash") {
      process.exit(1);
    }
    const prefix = process.env.MCP_HOST_TEST_ENV_VAR ? `${process.env.MCP_HOST_TEST_ENV_VAR}:` : "";
    return { content: [{ type: "text", text: `${prefix}${message}` }] };
  },
);

const transport = new StdioServerTransport();
await server.connect(transport);
