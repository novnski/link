import { bindings, defineConfig, defineContainer, exports } from "cf/config";
import * as entrypoint from "./worker.ts" with { type: "cf-worker" };

const name = process.env.LINK_LAB_NAME ?? "link-rehearsal-local";
const blue = process.env.LINK_LAB_BLUE;
const green = process.env.LINK_LAB_GREEN;
const hosted = Boolean(blue && green);
if (hosted && !/^link-qa-[a-f0-9]{12}$/.test(name))
  throw new Error("Choose a new disposable rehearsal name");
const app = defineContainer({
  name,
  schedulingPolicy: "durable-object",
  images: {
    blue: { reference: blue ?? "cloudflare/debian-trixie" },
    green: { reference: green ?? "cloudflare/debian-trixie" },
  },
  observability: { enabled: false },
});

export default defineConfig({
  worker: {
    name,
    entrypoint,
    compatibilityDate: "2026-12-21",
    workersDev: hosted,
    previewUrls: false,
    // Lab traffic includes synthetic approval URLs. Never store request logs.
    observability: {
      enabled: false,
      redactQueryString: true,
      traces: { enabled: false },
    },
    env: {
      LAB_KEY: bindings.secret(),
      PROFILE_ID: bindings.secret(),
      INTERNAL: bindings.secret(),
      VAULT: bindings.secret(),
      OWNER: bindings.secret(),
      SEAL: bindings.secret(),
      ...(!hosted
        ? { LOCAL_BLUE: bindings.secret(), LOCAL_GREEN: bindings.secret() }
        : {}),
      GATEWAY: bindings.durableObject({ worker: name, exportName: "Gateway" }),
      MODE: bindings.text(hosted ? "isolated-staging" : "local"),
    },
    exports: {
      Gateway: exports.durableObject({
        storage: "sqlite",
        ...(hosted ? { container: app } : {}),
      }),
    },
  },
  ...(hosted ? { containers: [app] } : {}),
});
