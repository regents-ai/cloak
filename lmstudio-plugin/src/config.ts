import { createConfigSchematics } from "@lmstudio/sdk";

export const configSchematics = createConfigSchematics()
  .field("model", "string", { displayName: "Model", hint: "Leave empty to let Cloak choose." }, "")
  .field(
    "route",
    "select",
    {
      displayName: "Route",
      hint: "Choose how Cloak answers this chat.",
      options: [
        { value: "rules", displayName: "Cloak's rules" },
        { value: "local", displayName: "This computer only" },
        { value: "economy", displayName: "Cheapest" },
      ],
    },
    "rules",
  )
  .build();

export const globalConfigSchematics = createConfigSchematics()
  .field("address", "string", { displayName: "Address", hint: "Cloak's address on this computer." }, "http://127.0.0.1:8742/v1")
  .field(
    "key",
    "string",
    { displayName: "Key", hint: "Make one in Cloak under Settings, Connected Apps.", isProtected: true, placeholder: "cloak-…" },
    "",
  )
  .build();
