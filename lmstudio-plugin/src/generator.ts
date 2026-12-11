import type { Chat, ChatMessage, GeneratorController } from "@lmstudio/sdk";
import { ask } from "./cloak.ts";
import { configSchematics, globalConfigSchematics } from "./config.ts";

/** Answers an LM Studio chat with Cloak: the chat goes to Cloak on this computer and Cloak's reply comes back. */
export async function generate(ctl: GeneratorController, chat: Chat) {
  const settings = ctl.getGlobalPluginConfig(globalConfigSchematics);
  const config = ctl.getPluginConfig(configSchematics);
  const question = {
    address: settings.get("address"),
    key: settings.get("key"),
    model: config.get("model"),
    route: config.get("route"),
    messages: chat.getMessagesArray().flatMap(openAIMessages),
    tools: ctl.getToolDefinitions(),
    signal: ctl.abortSignal,
  };
  const calls = await ask(question, (text) => ctl.fragmentGenerated(text));
  for (const call of calls) {
    ctl.toolCallGenerationStarted({ toolCallId: call.id });
    ctl.toolCallGenerationNameReceived(call.name);
    ctl.toolCallGenerationArgumentFragmentGenerated(call.arguments);
    let args: Record<string, unknown>;
    try {
      args = JSON.parse(call.arguments);
    } catch (error) {
      ctl.toolCallGenerationFailed(error as Error);
      continue;
    }
    ctl.toolCallGenerationEnded({ type: "function", id: call.id, name: call.name, arguments: args });
  }
}

// Text only: pictures and files in the chat are not sent.
function openAIMessages(message: ChatMessage): object[] {
  const role = message.getRole();
  if (role === "tool") {
    return message.getToolCallResults().map((result) => ({ role, tool_call_id: result.toolCallId, content: result.content }));
  }
  const calls = message.getToolCallRequests().map((call) => ({
    id: call.id,
    type: "function",
    function: { name: call.name, arguments: JSON.stringify(call.arguments ?? {}) },
  }));
  return [{ role, content: message.getText(), ...(calls.length > 0 && { tool_calls: calls }) }];
}
