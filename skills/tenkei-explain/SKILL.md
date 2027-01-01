---
name: tenkei-explain
description: Explain what a Tenkei law or counterexample means to the person who must decide on it. Use when they ask what a promise means, are surprised by a result, or are about to approve a new or changed law. Skip for plain fact lookups.
---

# Show the promise before asking for a decision

Withdraw any decision question you have pending. Keep the law's wording fixed while you explain it. If you now think the wording is wrong, propose that later as a separate change. Checks already running can continue. An earlier approval still stands.

1. Show what a caller does and sees. Use the real API, at most three calls, and the actual responses. Run it if you can, and say so if you did not.
2. Put one contrasting history beside it that differs in a single fact. For example, reserve the last unit twice with two IDs, then twice with one ID. Point at the response where they part. If the difference depends on order or hidden state, [draw](../tenkei-visualize/SKILL.md) both.
3. Say which of the two the law allows and where that comes from, such as a spec, a test or a person. If it comes only from the implementation, call it a guess.
4. Ask the person to describe the case or predict the next response. Answer what their words show they are missing. Change the example instead of repeating the explanation.

Stop and wait for the reply. Do not add a decision question to the same message.

When their reply matches the example, ask one question that names the behavior and its cost. For example, "Should a retry with the same ID return the first reservation, even if the item has since sold out?" A prediction, a question or a request to investigate is not an approval. Leave the law open and record it as undecided until they approve it in words.

After approval, continue with [design](../tenkei-design/SKILL.md). If the example exposed behavior nobody can explain, [explore](../tenkei-explore/SKILL.md) it first.
