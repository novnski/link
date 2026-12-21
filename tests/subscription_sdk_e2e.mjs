// Use the official client against an isolated Link process. No credential is printed.
import assert from "node:assert/strict";
import { Client, StreamableHTTPClientTransport } from "../target/shared/sdk/node_modules/@modelcontextprotocol/client/dist/index.mjs";

const client = new Client({name:"link-subscription-fixture",version:"1.0.0"},{
  versionNegotiation:{mode:{pin:"2026-07-28"}}
});
const transport = new StreamableHTTPClientTransport(new URL(process.argv[2]),{
  requestInit:{headers:{Authorization:"Bearer "+process.env.FIXTURE_BEARER}}
});
const filter = {resourcesListChanged:true, resourceSubscriptions:["skill://standalone/guide/refs/a.md"]};
const events = [];
let finish;
const delivered = new Promise(resolve=>{finish=resolve});
client.fallbackNotificationHandler = async notification=>{
  events.push(notification.method);
  if (notification.method === "notifications/resources/updated") {
    assert.equal(notification.params.uri,filter.resourceSubscriptions[0]);
    finish();
  }
};
try {
  await client.connect(transport);
  const subscription = await client.listen(filter);
  assert.deepEqual(subscription.honoredFilter,filter);
  const response = await fetch(process.argv[3],{method:"POST"});
  assert(response.ok);
  const alarm = setTimeout(()=>finish(),6500);
  await delivered;
  clearTimeout(alarm);
  assert.deepEqual(events,["notifications/resources/list_changed","notifications/resources/updated"]);
  await subscription.close();
  assert.equal(await subscription.closed,"local");
  console.log(JSON.stringify({client:"@modelcontextprotocol/client 2.6.0",events,closed:true}));
} finally {
  await client.close();
}
