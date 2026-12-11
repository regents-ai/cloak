import type { PluginContext } from "@lmstudio/sdk";
import { configSchematics, globalConfigSchematics } from "./config.ts";
import { generate } from "./generator.ts";

export async function main(context: PluginContext) {
  context.withConfigSchematics(configSchematics);
  context.withGlobalConfigSchematics(globalConfigSchematics);
  context.withGenerator(generate);
}
