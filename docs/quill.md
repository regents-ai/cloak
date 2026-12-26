# Quill

In the 0.12.0 beta, **Quill** opens straight into **Chat**. Press Command+Option+1 on Mac or Ctrl+Alt+1 on Windows and Linux to return to your conversation. You can use Chat and supervise agents with prediction matching turned off.

| Section | What you can do |
| --- | --- |
| Chat | Talk to your selected model. Choose **Predict** beside a saved personal chat to set up matching for that conversation. |
| Today | See requests, interrupted work, tasks completed in the past 24 hours and matches in the last loaded market list. Opening Today makes no market request. |
| Agents | Review requests, jobs and receipts. Open **Agent controls** to pause, redirect or stop work. |
| Memory | Open the encrypted forecast journal. Follow links to project memory and your AI profile in Local. |
| Predict | Choose sources per chat, compare market matches and adjust paper sizing for each source. |
| Research | Browse Yukon challenges, Patchbay discussions and Techtree options. Use Back to return to Research. |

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

## Load Coinbase events

**Load Coinbase markets** requests the first page of up to 100 open events using the Coinbase CLI and its selected environment. It requires Normal Web, an online session and market access. The request contains no chat text or topic filters. Once loaded, the list refreshes on the next day you visit Predict during that session. You can refresh manually. Only open events with a usable closing time are shown. A failed refresh suspends paper sizing until a successful refresh or an explicit switch to samples.

**Open Coinbase** opens Cloak’s existing Coinbase panel. Quill sends no order. To evaluate a real position, check the actual contract, settlement rules, price and fees separately. [Coinbase requires approval before a prediction trade](https://www.coinbase.com/blog/coinbase-for-agents-prediction-markets).

**Clear list and matches** stops daily refresh and removes today’s evidence. Replies already in progress can’t put it back. The source switches still apply to new turns.

**Pause all discovery** clears pending suggestions and evidence across chats. Messages sent while paused stay excluded. You can turn off a source while paused. Resume discovery to enable one. Locking or quitting Cloak clears permissions, daily data and sizing choices. Paranoid Mode and emergency stop also clear Quill state.

## Keep a personal forecast

With Conviction on, send “I don’t think Atlas 4 will be generally available by January 31, 2030.” After the reply, choose **Save my call** if the suggested date and side reflect your own view. This journal recognizes a narrow set of release phrases with a versioned product name and a deadline. You can use it without any market list.

Choose **Quill → Memory → Open journal** to read saved forecasts. Search by subject, quoted words, date, chat or status.

If a save is interrupted, opening the journal restores the last completed change. If a chat is unavailable, Quill hides its forecasts until it can verify the messages.

If another copy of Cloak changes a chat, restart the older copy to load the latest messages. Quill checks the saved chat again before saving or revising a forecast. If the chat changed, it drops the old suggestion and stops discovery for that chat. If only a forecast changed, reopen the journal before editing or forgetting it.

**Mark reviewed** clears the new indicator. **I changed my mind** reverses the call and preserves the original. **I didn’t mean that** withdraws the forecast, with a separate option to correct it. Dismissing or revising a call removes the original message from daily sizing.

**Forget** erases the forecast, its revisions and its daily match after confirmation. Other copies of Cloak using the same workspace remove it from view on their next refresh. Your original chat and other forecasts stay. Deleting the chat or making it temporary removes all its linked predictions.

Quill adds each confirmed change as a new encrypted record on this device. The journal references the original messages and stays out of shared notes, agent prompts and new transcripts. Record counts, sizes, order and revision links remain visible in the database. Forget does not erase independent backups.

For a separate pricing walkthrough, choose **Try a fictional forecast**. Compare public access with a private preview, a 60-second quote with an older one and a disputed outcome with a settled one. **Close example** discards that walkthrough.
