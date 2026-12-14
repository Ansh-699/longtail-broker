import { describe, expect, it } from "vitest";
import { inspectSlice } from "../../worker/src/watch.ts";
import { agentRefusal, belowMinimum, heartbeatLine, kitsLeft, needsKit, readMarket, signerLabels, span, tick, trailActions, utc, type AgentStatus, type Faucet, type Heartbeat, type Market } from "./model.ts";

const NOW = 1_797_243_000;
/** devSAMO as the seller agent reports it (`agent/API.md`). */
const market: Market = {
  mint: "Mint1", symbol: "devSAMO", name: "Orca devnet SAMO", pool: "Pool1", decimals: 9, measured_at: NOW - 10,
  mid_px: 10_038, r_token: "31290000000000000", r_usdc: 314_089_020_000, fee_bps: 20, net_buy_qty: 0, error: null,
};

describe("a devnet market", () => {
  it("is the pool the estimate and the preflight share while its measurement is fresh", () => {
    expect(readMarket(market, NOW)).toEqual({ depth: { rToken: "31290000000000000", rUsdc: "314089020000", midPx: "10038", feeBps: 20 }, flow: 0n, decimals: 9, measuredAt: NOW - 10 });
    // The program refuses a reference older than 120 seconds; so does the form.
    expect(readMarket({ ...market, measured_at: NOW - 120 }, NOW)).toHaveProperty("depth");
    expect(readMarket({ ...market, measured_at: NOW - 121 }, NOW)).toBe("The last pool measurement is 2 min old.");
  });

  it("says why there is no price instead of pricing from a failed or missing measurement", () => {
    expect(readMarket({ ...market, measured_at: NOW - 400, error: "the RPC is rate limiting the agent (HTTP 429)" }, NOW)).toBe("The last pool measurement is 6 min old: the RPC is rate limiting the agent (HTTP 429).");
    const never = { ...market, measured_at: null, mid_px: null, r_token: null, r_usdc: null, fee_bps: null, net_buy_qty: null };
    expect(readMarket(never, NOW)).toBe("The agent has no measurement of this pool.");
    expect(readMarket({ ...never, error: "the pool account is missing." }, NOW)).toBe("The agent has no measurement of this pool: the pool account is missing.");
    for (const change of [{ r_token: 0 }, { r_usdc: "0" }, { mid_px: 0 }, { fee_bps: 10_000 }, { fee_bps: 0.5 }, { decimals: null }, { decimals: 19 }, { net_buy_qty: -1 }, { r_token: "many" }]) {
      expect(readMarket({ ...market, ...change }, NOW), JSON.stringify(change)).toBe("The agent has no measurement of this pool.");
    }
  });

  it("runs the agent's slice rules on that pool: a tenth of net buying, the cap, 50 bps of impact, the floor", () => {
    const pool = readMarket({ ...market, net_buy_qty: 600_000_000_000 }, NOW);
    if (typeof pool === "string") throw new Error(pool);
    const [left, cap, floor] = [1_000_000_000_000n, 50_000_000_000n, 9_536n];
    expect(inspectSlice(left, cap, pool.flow, pool.depth, floor)).toMatchObject({ reason: "eligible", qty: 50_000_000_000n, impact: 1 });
    expect(inspectSlice(left, cap, 0n, pool.depth, floor)).toMatchObject({ reason: "flow", qty: 0n, out: null });
    expect(inspectSlice(left, 0n, pool.flow, pool.depth, floor).reason).toBe("disabled");
    expect(inspectSlice(left, cap, pool.flow, { ...pool.depth, rToken: "5000000000000" }, floor).reason).toBe("impact");
    expect(inspectSlice(left, cap, pool.flow, pool.depth, 10_039n).reason).toBe("floor");
  });
});

const status = (change: Partial<AgentStatus> = {}): AgentStatus => ({
  program: "Program1", cluster: "devnet", venue_name: "Orca Whirlpools",
  addresses: { agent: { address: "Agent1", lamports: 812_345_678, low_sol: false }, reporter: null },
  last_tick_at: NOW - 5, tick_seconds: 15, mandates_live: 2, listings_live: 1,
  caps: { live_listings: { cap: 6, used: 1 }, listings_per_day: { cap: 20, used: 3, resets_at: NOW + 3600 }, min_mandate_usdc_atoms: 50_000, min_sol_lamports: 50_000_000 },
  ...change,
});
const expected = { agent: "Agent1", program: "Program1" };

describe("the hosted agent", () => {
  it("is live for a minute after a tick, and silent in so many words after that", () => {
    expect(tick(NOW - 8, NOW)).toEqual({ live: true, text: "Last tick 8 s ago" });
    expect(tick(NOW - 60, NOW).live).toBe(true);
    expect(tick(NOW - 61, NOW)).toEqual({ live: false, text: "The agent has not ticked for 61 s" });
    expect(tick(NOW - 900, NOW, "The house agent")).toEqual({ live: false, text: "The house agent has not ticked for 15 min" });
    expect(tick(null, NOW)).toEqual({ live: false, text: "The agent has not ticked since it started" });
    // A clock a little ahead of the agent's is not a negative silence.
    expect(tick(NOW + 3, NOW)).toEqual({ live: true, text: "Last tick 0 s ago" });
    expect([span(119), span(120), span(7199), span(7200)]).toEqual(["119 s", "2 min", "119 min", "2 h"]);
  });

  it("lets a mandate be signed only for the agent this build names, on this program, ticking now", () => {
    expect(agentRefusal(status(), expected, NOW)).toBeNull();
    expect(agentRefusal(null, expected, NOW)).toMatch(/could not be read.*Nothing will be signed/);
    expect(agentRefusal(status({ last_tick_at: NOW - 75 }), expected, NOW)).toBe("The agent has not ticked for 75 s. A mandate signed now would lock tokens that nobody works. Nothing will be signed.");
    expect(agentRefusal(status({ last_tick_at: null }), expected, NOW)).toMatch(/^The agent has not ticked since it started\./);
    expect(agentRefusal(status(), { ...expected, agent: "Agent2" }, NOW)).toBe("The hosted agent is Agent1, not the Agent2 this page would name. Nothing will be signed.");
    expect(agentRefusal(status(), { ...expected, program: "Program2" }, NOW)).toMatch(/serves program Program1, not this page's Program2/);
    // A status with no agent in it names nobody: refuse.
    expect(agentRefusal({ ...status(), addresses: {} } as never, expected, NOW)).toMatch(/^The hosted agent is unknown/);
  });

  it("says before the tokens are locked that it leaves a mandate under its minimum alone", () => {
    expect(belowMinimum(status(), 50_000n)).toBeNull();
    expect(belowMinimum(status(), 47_680n)).toBe("The hosted agent leaves a mandate worth under 0.05 devUSDC at its floor alone. This one is worth 0.04768 devUSDC. Raise the quantity or the floor.");
    expect(belowMinimum(null, 1n)).toBeNull();
    expect(belowMinimum(status(), null)).toBeNull();
  });
});

describe("the heartbeat", () => {
  const beat = (alive: boolean) => ({ reachable: alive, alive, status: alive ? 200 : null, last_tick_at: alive ? NOW - 20 : null });
  const row = (ago: number, seller: boolean, house = true) => ({ at: NOW - ago, seller: beat(seller), house: beat(house) });
  const heartbeat = (rows: Heartbeat["rows"], seller: number | null = null, house: number | null = null): Heartbeat => ({ interval_seconds: 300, rows, seller_down_since: seller, house_down_since: house });

  it("says since when an agent has been down, from the Worker's own checks", () => {
    const rows = [row(30, false), row(330, false), row(630, true)];
    expect(heartbeatLine(heartbeat(rows, NOW - 330), "seller", NOW)).toEqual({ tone: "down", text: `Down since ${utc(NOW - 330)}.` });
    expect(heartbeatLine(heartbeat(rows, NOW - 330), "house", NOW)).toEqual({ tone: "up", text: `Alive at the last check, ${utc(NOW - 30)}.` });
    expect(utc(NOW - 330)).toBe("2026-12-14 10:04 UTC");
  });

  it("says at least an hour when every one of the twelve checks found it down", () => {
    const rows = Array.from({ length: 12 }, (_, i) => row(30 + i * 300, true, false));
    expect(heartbeatLine(heartbeat(rows, null, rows[11].at), "house", NOW).text).toBe(`Down for at least an hour (every check since ${utc(rows[11].at)}).`);
    // Eleven down after one alive is a known start, not "at least".
    expect(heartbeatLine(heartbeat(rows, null, rows[10].at), "house", NOW).text).toBe(`Down since ${utc(rows[10].at)}.`);
  });

  it("is unknown, never up, when there is no recent check to go by", () => {
    expect(heartbeatLine(null, "seller", NOW).tone).toBe("unknown");
    expect(heartbeatLine(heartbeat([]), "seller", NOW)).toEqual({ tone: "unknown", text: "Heartbeat unknown: no check has run yet." });
    // The newest row is older than eleven minutes: the cron itself has stopped.
    expect(heartbeatLine(heartbeat([row(660, true)]), "seller", NOW).tone).toBe("up");
    expect(heartbeatLine(heartbeat([row(661, true)]), "seller", NOW)).toEqual({ tone: "unknown", text: `Heartbeat unknown: the five-minute check last ran ${utc(NOW - 661)}.` });
    expect(heartbeatLine({ error: "x" } as never, "seller", NOW).tone).toBe("unknown");
  });
});

describe("the trail", () => {
  const known = { owner: "Owner1", agent: "Agent1", house: "House1" };
  const entry = (signer: string, ...actions: string[]) => ({ signer, actions });

  it("labels each signer owner, agent, house, bidder or other", () => {
    const trail = [
      entry("Owner1", "create_mandate"), entry("Agent1", "list_block"), entry("Agent1", "open_auction"),
      entry("BidderA", "place_bid"), entry("House1", "place_bid"), entry("BidderA", "reveal_bid"), entry("House1", "reveal_bid"),
      entry("Agent1", "clear"), entry("Agent1", "settle"), entry("Agent1", "claim_refund"), entry("Stranger", "claim_refund"),
      entry("Stranger"), entry("Owner1", "close_mandate"),
    ];
    expect(signerLabels(trail, known)).toEqual(["owner", "agent", "agent", "bidder", "house", "bidder", "house", "agent", "agent", "agent", "other", "other", "owner"]);
    // Without a known house address its wallet is a bidder like any other: it did place a bid.
    expect(signerLabels(trail, { ...known, house: null })[4]).toBe("bidder");
  });

  it("names what each transaction did, and says when it carried no Broker instruction", () => {
    expect(trailActions(["settle"])).toBe("Settle with the winner");
    expect(trailActions(["post_ref", "open_auction"])).toBe("Post the pool reference, Open the auction");
    expect(trailActions(["slice_swap"])).toBe("Swap a slice on Orca");
    expect(trailActions(["unknown_42"])).toBe("unknown_42");
    expect(trailActions([])).toBe("No Broker instruction (a token transfer)");
  });
});

describe("the starter kit", () => {
  it("is offered under 0.003 SOL or with none of the token, and not otherwise", () => {
    expect(needsKit(0n, 0n)).toBe(true);
    expect(needsKit(2_999_999n, 5_000_000_000n)).toBe(true);
    expect(needsKit(3_000_000n, 0n)).toBe(true);
    expect(needsKit(3_000_000n, 1n)).toBe(false);
  });

  it("counts the kits left today from the faucet's own numbers", () => {
    const faucet = (used: number) => ({ kits: { per_day: { cap: 8, used, resets_at: 0 }, per_hour: { cap: 2, used: 0 }, total: 12 } }) as Faucet;
    expect([kitsLeft(faucet(1)), kitsLeft(faucet(8)), kitsLeft(faucet(9))]).toEqual([7, 0, 0]);
  });
});
