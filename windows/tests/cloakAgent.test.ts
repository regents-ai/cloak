import assert from "node:assert/strict";
import test from "node:test";

import { isNewerAgentSnapshot } from "../src/lib/agentUi.ts";

test("isNewerAgentSnapshot enforces monotonic (generation, revision) ordering", () => {
  assert.equal(isNewerAgentSnapshot(null, { generation: 1, revision: 0 }), true);
  assert.equal(
    isNewerAgentSnapshot({ generation: 2, revision: 5 }, { generation: 2, revision: 4 }),
    false,
  );
  assert.equal(
    isNewerAgentSnapshot({ generation: 2, revision: 5 }, { generation: 2, revision: 5 }),
    true,
  );
  assert.equal(
    isNewerAgentSnapshot({ generation: 2, revision: 5 }, { generation: 2, revision: 6 }),
    true,
  );
  assert.equal(
    isNewerAgentSnapshot({ generation: 3, revision: 1 }, { generation: 2, revision: 99 }),
    false,
  );
  assert.equal(
    isNewerAgentSnapshot({ generation: 2, revision: 99 }, { generation: 3, revision: 0 }),
    true,
  );
});
