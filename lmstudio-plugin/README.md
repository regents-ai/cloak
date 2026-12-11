# Cloak for LM Studio

This add-on puts Cloak in LM Studio's model picker. When you chat with it, LM Studio hands the chat to the add-on, the add-on sends it to Cloak Incognito on this computer, and Cloak's reply comes back into the chat. Everything Cloak does to a request from a connected app applies: its Firewall, the app's Rules and its spending limits.

The add-on only talks to an address on this computer and refuses any other, so your Cloak key never leaves it.

## Setup

1. In Cloak, open **Settings → Connected Apps**, choose **Connect App…**, then **Create Key**. Copy the key: Cloak shows it once.
2. Install the add-on: from this folder, run `lms dev --install` (`lms` comes with LM Studio).
3. In LM Studio, open the add-on's settings and paste the key into **Key**.
4. Pick Cloak in LM Studio's model picker and chat.

## Settings

For the whole add-on:

- **Address**: Cloak's address on this computer, `http://127.0.0.1:8742/v1` unless you changed Cloak's port (development builds of Cloak use `8743`).
- **Key**: the key from step 1.

For each chat:

- **Model**: a model name from Cloak's list, such as `anthropic/claude-sonnet-4-6`. Left empty, the add-on asks Cloak for its list and uses the first model; with **This computer only** or **Cheapest** it asks for Cloak's own model for that route instead. Under **Cloak's rules**, a model override set for the app in Cloak wins over this setting.
- **Route**: **Cloak's rules** (the app's Rules in Cloak decide), **This computer only** (Cloak answers with its local model), or **Cheapest** (Cloak answers on this computer when it can and uses a cloud model only for harder chats).

## Limits

- Only the text of a chat is sent. Pictures and files you add in LM Studio are not sent to Cloak.
- The reply arrives in one piece rather than word by word, because Cloak finishes the whole reply before sending it.
- If Cloak's own local model is served by LM Studio, **This computer only** sends the chat from LM Studio to Cloak and back to LM Studio.
- The add-on has been checked against a stand-in for Cloak and a stand-in for LM Studio, not yet inside the LM Studio app. It is not listed on LM Studio's Hub.

## Development

With Node.js 22.18 or newer, from this folder:

```sh
npm ci
npm run typecheck
npm test
```

The tests run `generate` against a stand-in for Cloak on a random port on this computer and a stand-in for LM Studio that records what the add-on reports. `src/cloak.ts` holds the request to Cloak and reading its reply; `src/generator.ts` turns LM Studio's chat into that request and reports the reply back.
