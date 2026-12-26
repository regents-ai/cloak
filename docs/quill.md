# Quill

In the 0.12.0 beta, **Quill** opens straight into **Chat**. Press Command+Option+1 on Mac or Ctrl+Alt+1 on Windows and Linux to return to your conversation. You can use Chat and supervise agents with prediction matching turned off.

| Section | What you can do |
| --- | --- |
| Chat | Talk to your selected model. Choose **Predict** beside a saved personal chat to set up matching for that conversation. |
| Today | See requests, interrupted work, tasks completed in the past 24 hours and matches in the last loaded market list. Opening Today makes no market request. |
| Agents | Review requests, jobs and receipts. Open **Agent controls** to pause, redirect or stop work. |
| Memory | Open the encrypted forecast journal. Follow links to project memory and your AI profile in Local. |
| Predict | Compare Coinbase contracts with Chainagent evidence, watch a public question or size paper matches from selected chats. |
| Research | Browse Yukon challenges, Patchbay discussions and Techtree options. Use Back to return to Research. |

## Choose a prediction view

Open **Regents → All Apps → Predictions**. You can also find these choices on the Chainagent page in Regents.

| View | What you can do |
| --- | --- |
| **Cloak {Predict} only** | Compare your selected chat messages with Coinbase contracts, check prices and size paper positions. Try samples offline. No Chainagent pairing is needed. |
| **Chainagent only** | Check the H100 example or ask a question with a deadline. Use your paired agent to start, sync or stop watches without connecting Coinbase or enabling chat discovery. |
| **Combined** | Select a Coinbase contract, review the public terms, then ask Chainagent to watch it. Compare the latest price with the evidence and the agent’s estimate. |

Each view keeps its own draft. Switching views never submits a question, starts a watch or places an order. To compare a contract you opened in **Cloak {Predict} only**, choose **Combined**. To see just the evidence for a linked watch, choose **Chainagent only**. **Quill → Predict** still opens the combined view.

## Choose what Quill can read

In **Quill → Predict**, check the chat name. Turn on either or both sources for that chat. The chat status shows which sources are on.

- **Conviction** looks for forecasts in your sent messages, including voice transcripts you send as text. It can mistake pasted text for your opinion. Check the quote.
- **External Research** looks at completed model replies. The source shows the model selected for the turn. A reply can echo your words, make a mistake or repeat someone else’s forecast. It never enters your personal journal.

Only new turns in selected chats qualify. A queued draft stays out of Quill until you send it. The source choices at the time you send apply. Quill skips failed turns, temporary or isolated chats, Work tasks and messages with attachments. It uses the saved reply, so text removed before saving is excluded. Each chat keeps its existing model and network settings.

## Try the daily list offline

1. Enable both sources, then select **Try sample markets**. This loads three fictional events and replaces any Coinbase list.
2. Return to chat. Send “I think Atlas 4 will be public by January 31, 2030.” Wait for the reply. Reopen **Predict**. The Atlas 4 row should say **Conviction**, **Yes** and **Match 100**. Use **Open chat** to check the sentence.
3. In **Paper sizing**, open Conviction. Choose a $1,000 paper bankroll, the 98 column and the 0.50% row. The direct match now assigns $5 on paper. Leave External Research on **Watch** or choose its own threshold and size.
4. Send “Atlas 4 will not be public by January 31, 2030.” Both sides appear and the amount drops to zero. The same rule applies if one message contains both forecasts. **Ignore message** removes the whole message from daily matches and keeps the original chat.

Sample markets stay available overnight. Matches start fresh each day. A turn that crosses midnight stays out of both days’ paper amounts. If a Coinbase refresh fails while you’re using samples, choose **Resume sample markets** to keep exploring offline.

The two axes are minimum match score and share of a simulated bankroll. Both sources start at **98, Watch**. A score describes a wording rule. It gives no odds of winning or assurance that a model is correct.

| Minimum score | What can qualify |
| --- | --- |
| 100 | A direct Yes or No forecast with matching terms |
| 98 | Also explicit projections and equivalent public release phrases with the same deadline |
| 95 | Also matching statements with “likely” or “unlikely” |

The matcher looks for explicit English claims about questions beginning with “Will”. A question, mere topic overlap or a changed number is insufficient. It examines up to 128 short sentences per message, with a 64 KiB message limit. It can miss paraphrases and misread context. For each source and side, the list shows the strongest matching quote. Repeated mentions never add size. Agreement uses the smaller qualifying nonzero amount. Disagreement blocks both sides. Events use the shared budget in closing order.

These are paper amounts that update with the settings and evidence. No price, fill, profit or settlement is assumed. **Copy paper summary** copies only the event ID, side, simulated amount and simulation label.

## Follow a question in Cloak {Predict}

In **Chainagent only** or **Combined**, choose **Watch H100** to review the March 2027 example. **Check evidence** reads the public chain without starting a watch. Only finalized March prices count. The rounded average must exceed $2.60 per GPU hour. The [H100 example](https://chainagent.ai/chains/8b611c48-c5f8-46ff-bef5-6107cd166610) follows Polymarket rules. In **Combined**, **Find H100 on Coinbase** runs a separate search and can return no matches.

To follow any other question, type it in the question field and set an end date in UTC within a year. Choose **Review question**. A listing is optional. Include a measurable outcome, deadline and deciding source if you know it. For example, “Will the port authority reopen the east terminal by January 31?”

**Start paper watch** creates a private prediction chain using the Regents CLI and your existing Chainagent pairing. Use public questions only. Chainagent sends the question to web search. The research model receives that question, any reviewed public contract terms and the evidence it finds. It can check feeds, monitor dated publisher pages and look for counterevidence. Checks run on the server while Cloak is closed and use the existing research allowance. A watch can stay open without a reliable source or estimate.

**Sync my watches** shows recent watches, what changed and when the agent will check again. **Open chain** shows dated evidence and links after browser confirmation. **Stop watch** and then **Stop and clear** ends monitoring and clears collected readings. Your original chain remains. You can also start or stop a watch in the Chainagent prediction editor.

## Load Coinbase events

**Load markets** requests the first page of up to 100 open events using the Coinbase CLI and its selected environment. It requires Normal Web, an online session and market access. The request contains no chat text or topic filters. Once loaded, the list refreshes on the next day you visit Predict during that session. You can refresh manually. Only open events with a usable closing time are shown. A failed refresh suspends paper sizing until a successful refresh or an explicit switch to samples.

**Coinbase account** opens the existing connection panel. **Search Coinbase** sends your typed query to Coinbase. Choose **Contracts** and then **Rules & price**. Check the outcome, settlement terms, expiry and last trade. A last trade is a historical observation. Cloak labels quotes more than 15 minutes old as stale.

**Review paper watch** shows the event, symbol, outcome, expiry and rules. Starting the watch sends the public terms to Chainagent. Your credentials, prices, chats and paper sizes stay here. **Check Coinbase** and **Refresh price & evidence** read the latest watch and reopen the exact contract with the selected account. If the event or rules change, review it again. The paper estimate refers to Yes on the question. The price belongs to the labeled outcome. Predict sends no orders or payments.

Pausing, clearing, locking or closing Cloak leaves hosted watches running. Use **Stop watch** to stop collection on Chainagent.

**Clear list and matches** stops daily refresh and removes today’s chat matches. Chainagent watches stay available. Replies already in progress can’t put it back. The source switches still apply to new turns.

**Pause local discovery** clears pending suggestions and evidence across chats. Messages sent while paused stay excluded. You can turn off a source while paused. Resume discovery to enable one. You can still check and manage watches in **Chainagent only** while chat discovery is paused. Locking or quitting Cloak clears permissions, daily data and sizing choices. Paranoid Mode and emergency stop also clear Quill state.

## Keep a personal forecast

With Conviction on, send “I don’t think Atlas 4 will be generally available by January 31, 2030.” After the reply, choose **Save my call** if the suggested date and side reflect your own view. This journal recognizes a narrow set of release phrases with a versioned product name and a deadline. You can use it without any market list.

Choose **Quill → Memory → Open journal** to read saved forecasts. Search by subject, quoted words, date, chat or status.

If a chat is unavailable, Quill hides its forecasts until it can verify the messages. If another copy of Cloak saved a new chat or turn, restart the older copy to load it. If only a forecast changed, reopen the journal to see the latest version before editing or forgetting it.

**Mark reviewed** clears the new indicator. **I changed my mind** reverses the call and preserves the original. **I didn’t mean that** withdraws the forecast, with a separate option to correct it. Dismissing or revising a call removes the original message from daily sizing.

**Forget** erases the saved forecast and its history after confirmation. Your chat stays. Deleting the chat or making it temporary removes linked predictions. The journal stores confirmed calls as encrypted records with references to the original messages. It stays out of shared notes, agent prompts and new transcripts. Record counts, sizes, order and revision links remain visible in the database. Forget does not erase independent backups.

For a separate pricing walkthrough, choose **Try a fictional forecast**. Compare public access with a private preview, a 60-second quote with an older one and a disputed outcome with a settled one. **Close example** discards that walkthrough.
