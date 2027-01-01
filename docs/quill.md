# Quill

Select the feather in the sidebar to open **Quill → Chat**. If an attachment needs attention, your draft stays in place. Preview files with matching names before removing one. Press Command+Option+1 on Mac or Ctrl+Alt+1 on Windows and Linux to return to your conversation. You can use Chat and supervise agents with prediction matching turned off.

In **Quill → Chat**, choose **… → Rename** beside a chat. Press Return to save or Esc to cancel. Your draft stays put. Choose **+ New** to start a chat outside the search results.

| Section | What you can do |
| --- | --- |
| Chat | Talk to your selected model. Choose **Predict** beside a saved personal chat to set up matching for that conversation. |
| Today | See requests, interrupted work, tasks completed in the past 24 hours and matches in the last loaded market list. Opening Today makes no market request. |
| Agents | Review requests, jobs and receipts. Open **Agent controls** to pause, redirect or stop work. |
| Memory | Open the encrypted forecast journal. Follow links to project memory and your AI profile in Local. |
| Predict | Match selected chats to markets on paper. Optionally compare the results with evidence from Chainagent. |
| Research | Browse Yukon challenges, Patchbay discussions and Techtree options. Use Back to return to Research. |

## Follow a handoff

In **Quill → Chat**, use a local model and choose **Agent** in a project you trust. Ask Quill to get a second opinion from a connected agent.
When work is handed off, expand **Team** beneath the reply. The strip marks when a request started and when its status changed.
A solo reply has no Team strip.

- **Review** opens the matching request in **Agents**. Check the recipient and what will be shared before deciding.
- **Sent** means Cloak posted the request to the project inbox. The agent may read it and reply later. Declining one request keeps the others intact.
- **Open result** shows the answer for that assignment. If two requests went to the same agent, check the number beside its name.
- **Reply** addresses a follow-up to the sender. If Quill hasn’t used the result yet, choose **Continue** to prepare a draft for Quill. Edit the draft or undo the insertion before choosing **Send**.

Stopping Voice ends the conversation. It cannot recall a message already posted to the project inbox.

## Talk to Quill

Live local conversations require Mac beta 4 build 2682 or later. On earlier builds, choose **Cloak → Check for Updates**.
If the transcript shows only a dot, stop listening and type in **Quill → Chat**.

1. On macOS 26 or later, start a local model and open **Local → Voice**. To try it with the mic off, choose **Play example**.
2. Click the microphone and allow access if asked. Ask “How many days are in six weeks?” Pause for a spoken answer.
3. Ask “How many hours is that?” You can interrupt the reply. Switching apps keeps the microphone on.
4. Click the wave in the Mac menu bar to stop listening. In Cloak, choose **Stop voice**, press Escape or say “Stop listening”.
5. Choose **Show conversation** to read the full transcript.

As you speak, the small squares below your words follow your voice. They move to new words and corrections.
You can select the text or keep typing after the last dictated word. Turn on **Reduce Motion** in system settings to hide the animation.

### Choose speech recognition

In **Local → Voice → Speech to Text**, choose **Download** next to **TinyASR**.
The download shows as 36.3 MB in Cloak. Use Normal Web for the download. You can then switch back to Local only.
On macOS 26 or later, open **Quick Bar** and choose **Dictation language** before starting the microphone.
Cloak uses the installed pack for English, Spanish, Italian and Portuguese dictation.
Choose another supported language or remove the pack to use on-device Apple Speech.

On Mac, Windows and Linux, import a mono or stereo PCM WAV file up to 32 MB in **Voice Notes**.
TinyASR detects which of the four languages the recording uses. Audio stays on your device.
**Read Aloud** uses a separate Supertonic download. A local chat model answers questions.

### Correct a question

Change your wording before you pause. The transcript updates in place. A clock means Quill is sending the question.
One check means the model has started responding. Two checks mean the reply is complete. A stop symbol marks an interrupted turn.
For longer replies Quill can read the first sentence while the rest is still being written.
Say “Wait” to interrupt the answer, then ask your revised question. Say “Stop listening” to end the call.
If Quill misses a short command, use the menu bar wave or **Stop voice**. Check important answers against the source.

### Find a control

Keep Cloak in front and ask “What can you do here?” Quill lists groups it can point to in this window.
Say “Tabs” to hear the available tabs, then name one or say “Show me the second one.”
You can also describe what you need. The local model can suggest a match from the choices.

Say “Next” or “Previous” to move the ring. In **Local → Voice**, try “Show me the language,”
then “To,” then “No, the other one.” The ring moves to **From**. If several choices remain,
Quill asks which one you mean. You decide whether to click.

Moving the pointer, typing, switching pages or leaving Cloak clears the choice.
It also clears after ten seconds without a reply.

### Ask about integrations

Try “Suggest a Cloak workflow for model downloads.” Quill can explain where to check model fit and
review a proposal in Swarm. Asking for a workflow leaves the download and permissions unchanged.

Ask “Which tools can you use?” to check project access and available integrations.
A highlight never presses a button or grants access.

### Press buttons in one Mac window

Use **Local only** or an **Offline Session** on macOS 26 or later. Live Screen requires Mac Accessibility access.
Open **Quill → Agents → Agent controls**, choose **Start voice control** and switch to the window you want to use.
Say “Click Next” or name a button. If you say “Open the second note” and the notes are still loading,
say “Actually, the green one” to replace the request. Completed presses stay in effect.

Say “Cancel” to clear pending steps and keep listening. Say “Stop” to end control.
Switching away from that window also ends control. Sessions last up to five minutes.
Use English button names. Quill reads button labels on your Mac. It does not read the document behind a button.
Keep passwords, payments and approvals in your own hands.

### Start a project task by voice

Choose **Local only** or an **Offline Session**. Open an Agent chat with an approved project and a local model.
Leave the draft empty and start voice. Name a file in your project, for example “Ask Nanocode to read README.md and summarize it.”
Ask “Team status” to check progress. A second opinion uses a local reviewer when available.
An external handoff requires a separate action in Team. Voice cannot approve changes or contact a peer.

### Guide a running task

With **Local Only** or an enforced offline session, start a Quill project task using the built-in local model.
Open **Quill → Agents → Agent controls** and choose **Guide by voice** on that task.
If a task is reading a daily report, try “Read the weekly report instead.” The same project permissions and review steps apply.

Say “Wait” to pause, give a new direction and say “Resume” to continue. Say “Stop the task” to request cancellation.
Move the pointer in Cloak, type or switch apps to pause. The current step may finish before **Paused** appears.
In Chat, expand the steps under the reply to check what Quill could confirm. Check an uncertain result before trying again.
Ending voice discards any direction still waiting to be sent. Use the task’s **Stop** button to end the task itself.

### Dictate a draft

An empty **Quick Bar** set to **Local** can also start a call. Choose an installed speech language first.
To dictate a draft for review, hold **Control+Shift+Space**, release to edit and choose **Send** when ready.
Escape cancels dictation. Earlier versions of macOS support on-device dictation where available.

## Voice Notes

In **Local → Voice**, save a note before summarizing it.
Check the summary and tasks against the transcript. An empty list means the model found no tasks.
For offline translation, choose two different languages from English, French, German, Italian, Portuguese and Spanish.
Accuracy depends on the local model. Check dates, amounts and names against the source.

## Start with a question

Open **Regents → All Apps → Predictions**. Choose a view and enter a public topic, such as “H100 rental prices in March 2027”.

| View | What you can do |
| --- | --- |
| **Coinbase Markets** | Browse the selected Coinbase account’s events. Search, check settlement rules and compare prices. |
| **Cloak {Predict}** | Match a saved conversation to open markets on paper. Choose **Load Chainagent evidence** to compare an existing watch. |

**Quill → Predict** opens **Cloak {Predict}**. The two tabs keep separate drafts. Switching tabs starts no watch and places no order. **Regents → Chainagent → Manage watches** opens the separate product where you can start or stop a watch.

## Match a Quill Voice forecast

1. In a saved personal chat, open **Quill → Predict → Options**. Check the chat name and turn on **My words**. Leave **Model replies** off to match just your own messages. With Normal Web online and no list selected, Predict loads public Kalshi questions automatically.
2. Return to the same chat. Dictate “I think two SpaceX Starships will dock together before 2028.” Send the transcript and wait for the reply. You can keep talking while the list loads.
3. Open **Predict**. Matches appear first. If the [Starship event](https://www.coinbase.com/predictions/event/KXSTARSHIPDOCK-28) is still open and eligible, check the original sentence, side and rules. The contract requires successful docking in stable Earth orbit.
4. Change the year to 2027 or ask a question instead. Neither message matches this contract. A wording score measures how closely the forecast matches the question. It says nothing about the chance of success.
5. **Watch** assigns zero. To try paper sizing, choose **Options → Conviction**, select a paper bankroll and set the maximum share and minimum wording score. Include a probability with the forecast. For example, send “I think two SpaceX Starships will dock together before 2028. Yes: 70%.” **Ignore message** removes the message from the comparison.

### Public markets

**Discover markets** loads the public list even if no chats are selected. You can filter it by topic on this device. Predict downloads public event titles and checks batches of possible Yes or No contracts. The requests are the same regardless of your messages. Kalshi sees the network request and the public event IDs. The matcher sends no chat text, inferred topics or account credentials.

Only open events with one active binary contract, matching identifiers and identical questions qualify. The last trade, prices, whole contracts available and time of each check come from a public Kalshi snapshot. The amount shown next to each ask is the number of whole contracts available at that price. Coinbase may show a different selection or price. Public matching requires no Coinbase login and starts no hosted watch.

Choose **Refresh public markets** for a new snapshot. Predict checks again the next day when you visit with matching enabled. **Clear list and matches** stops the current check. Choose **Discover markets** to start again. A failed refresh suspends sizing until the next successful load.

To inspect one contract, paste its Coinbase event link and choose **Match public event**. Only the event ID goes to Kalshi. The snapshot replaces the list. Editing the link hides the previous result. Choose **Refresh public event** for a new price, or clear the field and choose **Discover markets** to restore the wider list. Filtering changes the count and amount shown. It leaves the shared budget unchanged.

## Ask an AI for help

Choose **Ask AI** after typing a topic, or **Refine with AI** on a contract or watch. Pick one of these paths.

- **Open local chat** opens a new local chat. Cloak uses your active on-device model or the default installed model. Review the draft and send it. The first short reply uses direct generation on the built-in engine. You can change the reasoning effort before sending. Other chats keep their usual settings.
- **Open cloud chat** opens a new chat using an allowed cloud route. Check the provider and model before sending. This option requires an online session.
- **Copy prompt** puts the request on your clipboard. Paste it into your desktop assistant. Copy its complete reply and choose **Paste reply** in Cloak. For questions, a local agent already connected to Cloak’s Regents tools can also leave a draft. Choose **Check connected agent** to retrieve it.

Cloak includes the topic and any chosen deadline. It leaves out earlier conversations, your personal profile, account details and balances. You decide what to share with a provider. Anything you paste into another app follows that app’s privacy settings.

Enter a date to keep your deadline. If you leave it blank, the AI identifies the event’s last day. Cloak adds a week for results to arrive. If the AI can’t identify a date, Cloak suggests 30 days. Check the suggestion against the source’s reporting schedule.

From Chat, choose **Return to Predict**. Compare the suggestion with your original wording. Check the numbers, comparison and date. Choose **Use search** to fill in the market search or **Use question** to fill in a watch. You can edit either before continuing. **Discard** keeps your original draft. A new suggestion leaves existing watches and their evidence intact.

If a reply is incomplete, reopen the chat and ask the model to use the labels from the original draft. For a desktop reply, use the most recently copied request. A reply from another request won’t apply.

## Choose what Quill can read

In **Quill → Predict → Options**, check the chat name. Turn on either or both sources for that chat. The chat status shows which sources are on.

- **Conviction** looks for forecasts in your sent messages, including Quill Voice transcripts you send. It can mistake pasted text for your opinion. Check the quote.
- **External Research** looks at completed model replies. The source shows the model selected for the turn. A reply can echo your words, make a mistake or repeat someone else’s forecast. It never enters your personal journal.

Only new turns in selected chats qualify. A queued draft stays out of Quill until you send it. The source choices at the time you send apply. Quill skips failed turns, temporary or isolated chats, Work tasks and messages with attachments. It uses the saved reply, so text removed before saving is excluded. Each chat keeps its existing model and network settings.

## Set a paper amount

In **Predict → Options → Paper sizing**, choose **Conviction** or **External Research**. The two settings share a paper bankroll. Both start at **Watch**. No orders are placed.

- Move the dot left or right to set the minimum wording match. 95 includes “likely” and “unlikely”. 98 includes projections. 100 requires a direct forecast. These scores measure wording. They don’t predict the outcome.
- Move the dot up or down to set a cap of 0% to 5% per event in 0.25% steps. At 0%, you only watch. On a $1,000 paper bankroll, 0.25% allows up to $2.50 and 5% allows up to $50.
- You can click the graph or use Tab and the arrow keys. The amount updates as you move the dot.

## Try the daily list offline

1. In **Options**, select **Try sample markets**, then enable both sources. This loads three fictional events instead of requesting a public list.
2. Return to chat. Send “I think Atlas 4 will be public by January 31, 2030.” Wait for the reply. Reopen **Predict**. The Atlas 4 row should say **Conviction**, **Yes** and **Match 100**. Use **Open chat** to check the sentence.
3. In **Options → Paper sizing**, open Conviction. Choose a $1,000 paper bankroll, then move the dot to a minimum match of 98 and a 0.50% share. The direct match now assigns $5 on paper. Leave External Research on **Watch** or choose its own threshold and size.
4. Send “Atlas 4 will not be public by January 31, 2030.” Both sides appear and the amount drops to zero. The same rule applies if one message contains both forecasts. **Ignore message** removes the whole message from daily matches and keeps the original chat.

Sample markets stay available overnight. Matches start fresh each day. A turn that crosses midnight stays out of both days’ paper amounts. If a Coinbase refresh fails while you’re using samples, choose **Resume sample markets** to keep exploring offline.

The two axes are minimum match score and share of a simulated bankroll. Both sources start at **98, Watch**. A score describes a wording rule. It gives no odds of winning or assurance that a model is correct.

| Minimum score | What can qualify |
| --- | --- |
| 100 | A direct Yes or No forecast with matching terms |
| 98 | Also explicit projections and equivalent public release phrases with the same deadline |
| 95 | Also matching statements with “likely” or “unlikely” |

The matcher looks for explicit English claims about questions beginning with “Will”. It treats single digits and their spelled-out equivalents alike. A question, mere topic overlap or a changed number is insufficient. It examines up to 128 short sentences per message, with a 64 KiB message limit. It can miss paraphrases and misread context. For each source and side, the list shows the strongest matching quote. Repeated mentions never add size. Agreement uses the smaller qualifying nonzero amount. Disagreement blocks both sides. Events use the shared budget in closing order.

### How a paper estimate works

Write a forecast, then put one probability in the next sentence or on the next line. Use “Yes: 70%.”, “No: 30%.” or “70% Yes probability.” A separate number, a question, or conflicting labels cannot set a price. Quoted passages and block quotes are skipped. Messages without a clear probability can still match a market for watching.

For a public market, Predict compares the forecast side with the current asking price. For example, “30% Yes probability” implies 70% No. At an 83¢ No ask, Predict passes. At 90% No and the same price, a $2.50 cap allows three whole contracts for $2.49. If only one is available, the estimate is 83¢. The smaller probability and budget apply when two eligible sources agree.

The last trade never substitutes for an offer. A missing quantity, price at or above the estimate, offline session, refresh in progress, or check older than 60 seconds leaves the paper amount at zero. Refresh for a new comparison. A fresh quote is a current estimate, never a fill at the time of a past message.

The simulated budget reserves costs rounded up to cents per event. The row shows the exact cost before fees. **Copy paper summary** copies the public event ID, side, amount, quantity, price, time and source, without the chat. Samples use fictional budgets. Predict sends no orders and makes no assumption about execution, profit or settlement.

## Follow a question in Cloak {Predict}

In **Cloak {Predict}**, choose **Try H100 → Run on device**. This checks the [Ornn H100 SXM rental index](https://data.ornn.com/markets/h100-sxm) once. Use Normal Web for the public data. No hosted watch or Coinbase login is needed for the forecast. Run again to refresh.

Cloak counts a price only after Ornn publishes the next day. A local model chooses the last 7 or 30 confirmed days as a guide, or declines to make a call. Cloak uses that average for the remaining March days, keeps the first confirmed March values it sees on this device, then rounds the full month to cents. A rounded average of $2.60 answers **No**. The [daily rules](https://polymarket.com/event/h100-average-rental-price-in-march-2027) require **more than** $2.60. A projection is conditional. It carries no probability or stake. When the history is long enough, Cloak shows how both baselines compared with the last 31 confirmed days. If the model waits, you can still see each scenario.

The same button checks a public [Kalshi event](https://api.elections.kalshi.com/trade-api/v2/events/KXH100MS-27MAR) and, if connected, searches Coinbase for March 2027 H100 GPU rentals. The [related Coinbase listing](https://www.coinbase.com/predictions/event/KXH100MS-27MAR) uses hourly observations. A signed-in device can still lack market access. The price check works independently. A possible match needs a separate review.

In **Cloak {Predict}**, **Try H100 → Check Chainagent** reads the [public example](https://chainagent.ai/chains/8b611c48-c5f8-46ff-bef5-6107cd166610). Choose **Review in Chainagent** to review a separate hosted watch.

To follow another question, open **Regents → Chainagent → Manage watches**, type it and choose a date within a year using YYYY-MM-DD in UTC. Leave the date blank for a 30-day manual watch or use **Ask AI** to work from the event date. Choose **Review question**. A listing is optional. Include a measurable outcome, deadline and deciding source if you know it. For example, “Will the port authority reopen the east terminal by January 31?”

**Start paper watch** creates a private prediction chain using the Regents CLI and your existing Chainagent pairing. Use public questions only. Chainagent sends the question to web search. The research model receives that question, any reviewed public contract terms and the evidence it finds. It can check feeds, monitor dated publisher pages and look for counterevidence. Checks run on the server while Cloak is closed and use the existing research allowance. A watch can stay open without a reliable source or estimate.

**My watches** shows recent watches, what changed and when the agent will check again. **Open chain** shows dated evidence and links after browser confirmation. **Stop watch** and then **Stop and clear** ends monitoring and clears collected readings. Your original chain remains. You can also start or stop a watch in the Chainagent prediction editor.

## Load Coinbase events

In **Coinbase Markets**, the selected Coinbase CLI profile needs permission to read markets. A connected profile can have access to other services and still lack market access. Use **Cloak {Predict}** for public discovery without a Coinbase login.

**Browse Coinbase** requests the first page of up to 100 open events through the selected Coinbase profile. It requires Normal Web and an online session. This request contains no chat text or topic filters. Only open events with a usable closing time appear. An event name alone cannot price a paper position.

**Options → Coinbase account** opens the existing connection panel. Press Return in **Coinbase Markets** or choose **Search Coinbase** to send the query to Coinbase. Choose the market title, then an outcome to see the rules and price. Check the outcome, settlement terms, expiry and last trade. Cloak labels last trades more than 15 minutes old as stale.

Some Coinbase events include rules with no separately priced contract. For eligible Kalshi events, **Open in Cloak {Predict}** puts the link in the Predict field. If you already have a different draft there, **Copy event link** lets you keep it. Coinbase search results stay in the tab where you opened them. Review the link and choose **Match public event** to see the public Kalshi price. Check the terms before comparing results.

**Review in Chainagent** opens a separate review showing the event, symbol, outcome, expiry and rules. Starting the watch sends the public terms to Chainagent. Your credentials, prices, chats and paper sizes stay here. **Check Coinbase** and **Refresh price & evidence** read the latest watch and reopen the exact contract with the selected account. If the event or rules change, review it again. The paper estimate refers to Yes on the question. The price belongs to the labeled outcome. Predict sends no orders or payments.

Pausing, clearing, locking or closing Cloak leaves hosted watches running. Use **Stop watch** to stop collection on Chainagent.

**Options → Clear list and matches** stops daily refresh and removes today’s chat matches. Chainagent watches stay available. Replies already in progress can’t put it back. The source switches still apply to new turns.

**Pause discovery** clears pending suggestions and evidence across chats. Messages sent while paused stay excluded. You can turn off a source while paused. Resume discovery to enable one. You can still check and manage watches in **Chainagent** while chat discovery is paused. Locking or quitting Cloak clears permissions, daily data and sizing choices. Paranoid Mode and emergency stop also clear Quill state.

## Keep a personal forecast

With Conviction on, send “I don’t think Atlas 4 will be generally available by January 31, 2030.” After the reply, choose **Save my call** if the suggested date and side reflect your own view. This journal recognizes a narrow set of release phrases with a versioned product name and a deadline. You can use it without any market list.

Choose **Quill → Memory → Open journal** to read saved forecasts. Search by subject, quoted words, date, chat or status.

If a save is interrupted, opening the journal restores the last completed change. If a chat is unavailable, Quill hides its forecasts until it can verify the messages.

If another copy of Cloak changes a chat, restart the older copy to load the latest messages. Quill checks the saved chat again before saving or revising a forecast. If the chat changed, it drops the old suggestion and stops discovery for that chat. If only a forecast changed, reopen the journal before editing or forgetting it.

**Mark reviewed** clears the new indicator. **I changed my mind** reverses the call and preserves the original. **I didn’t mean that** withdraws the forecast, with a separate option to correct it. Dismissing or revising a call removes the original message from daily sizing.

**Forget** erases the forecast, its revisions and its daily match after confirmation. Other copies of Cloak using the same workspace remove it from view on their next refresh. Your original chat and other forecasts stay. Deleting the chat or making it temporary removes all its linked predictions.

Quill adds each confirmed change as a new encrypted record on this device. The journal references the original messages and stays out of shared notes, agent prompts and new transcripts. Record counts, sizes, order and revision links remain visible in the database. Forget does not erase independent backups.

For a separate pricing walkthrough, choose **Try a fictional forecast**. Compare public access with a private preview, a 60-second quote with an older one and a disputed outcome with a settled one. **Close example** discards that walkthrough.

**Money** groups Coinbase for Agents, wallets and funding under **Accounts**. Use **Payments** to review proposals, fund AI, swap or check activity. **Private Money** contains the privacy protocols. The Coinbase card under Work opens the same account as Money. Connecting an account and enabling prediction discovery are separate choices.
