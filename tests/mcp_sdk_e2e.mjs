// Independent SDK client. Install only under the disposable target directory.
import { Client, StreamableHTTPClientTransport } from "../target/shared/sdk/node_modules/@modelcontextprotocol/client/dist/index.mjs";
import assert from "node:assert/strict";
const revision = "2026-07-28";
const client = new Client(
  { name: "link-fixture", version: "1.0.0" },
  { versionNegotiation: { mode: { pin: revision } }, capabilities: { elicitation: { form: {} } } }
);
const prompts = [];
client.setRequestHandler("elicitation/create", async ({ params }) => {
  prompts.push(params.message);
  return {action:"accept",content:{answer:params.message}};
});
const transport = new StreamableHTTPClientTransport(new URL(process.argv[2]), {
  requestInit:{headers:{Authorization:"Bearer "+process.env.FIXTURE_BEARER}}
});
try {
  await client.connect(transport);
  const catalog = await client.listTools();
  assert(catalog.tools.some(t=>t.name==="call"));
  const resources = await client.listResources();
  const skill=resources.resources.find(r=>r.uri.includes("example/guide"));
  const read=await client.readResource({uri:skill.uri});
  assert.equal(read.contents[0].text,"Fixture guide");
  const result=await client.callTool({name:"call",arguments:{calls:{path:"tools.example.ask",input:{}}}});
  assert.deepEqual(prompts,["First","Second"]);
  assert.equal(result.structuredContent.execution.value.value,"First-Second!");
  console.log(JSON.stringify({sdk:"@modelcontextprotocol/client 2.6.0",revision,rounds:prompts.length}));
} finally {
  await client.close();
}
