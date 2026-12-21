import assert from "node:assert/strict";
import { Client, StreamableHTTPClientTransport } from "../target/shared/sdk/node_modules/@modelcontextprotocol/client/dist/index.mjs";
import { SkillsClient } from "../target/shared/sdk/node_modules/@modelcontextprotocol/client/dist/ext/skills/index.mjs";

const client = new Client({name:"link-skills-fixture",version:"1.0.0"},{
  versionNegotiation:{mode:{pin:"2026-07-28"}}
});
const transport = new StreamableHTTPClientTransport(new URL(process.argv[2]),{
  requestInit:{headers:{Authorization:"Bearer "+process.env.FIXTURE_BEARER}}
});
try {
  await client.connect(transport);
  const sdk = new SkillsClient(client);
  const entries = await sdk.list();
  const canonical = entries.skills.find(s=>s.uri==="skill://standalone/guide/SKILL.md");
  assert(canonical);
  const {skill} = await sdk.get(canonical.uri);
  const body = await sdk.read(skill);
  const file = await sdk.read(skill,"assets/icon.bin");
  assert(body.verified && body.text.includes("on-demand instructions"));
  assert(file.verified);
  assert.deepEqual([...file.bytes], [0, 255, 1, 2]);
  console.log(JSON.stringify({client:"@modelcontextprotocol/client 2.6.0",verifiedFiles:2,bytes:file.bytes.length+body.bytes.length}));
} finally {
  await client.close();
}
