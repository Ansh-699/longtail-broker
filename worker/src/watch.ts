import { dumpOut, meetsMin } from "../../clients/broker/src/math.ts";
import type { Snapshot } from "./coingecko.ts";

type Book = { rToken: string | bigint; rUsdc: string | bigint; feeBps: number };

// Same atomic units, impact ceiling and payment rounding as agent/src/rules.rs.
export function inspectSlice(left: bigint, max: bigint, flow: bigint, depth: Book, floor: bigint) {
  const limit = left < max ? left : max;
  const qty = flow / 10n < limit ? flow / 10n : limit;
  const total = BigInt(depth.rToken) + qty;
  const impact = qty > 0n ? Number((qty * 10000n + total - 1n) / total) : 0;
  const out = qty > 0n ? dumpOut(qty,depth.rToken,depth.rUsdc,depth.feeBps) : null;
  const reason = max === 0n ? "disabled" : !qty ? "flow" : impact > 50 ? "impact" :
    out === null || !meetsMin(qty,out,floor) ? "floor" : "eligible";
  return { reason, qty, impact, out } as const;
}

export function observe(q: Snapshot) {
  const unit = 10n ** BigInt(q.decimals);
  const floor = BigInt(q.midPx) * 95n / 100n;
  const { reason, qty, impact, out } = inspectSlice(1000n*unit,50n*unit,BigInt(q.flow),q,floor);
  return { symbol:q.symbol, asOf:q.asOf, floor:String(floor), flow:q.flow, reason,
    qty:String(qty), impact, out:out === null ? null : String(out) };
}
export type Observation = ReturnType<typeof observe>;
