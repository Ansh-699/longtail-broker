/** `broker::Error`, with a sentence a person can act on. `test/fixtures.test.ts` fails when the list differs from the program's. */
import { KIT_ERRORS, programError, type ErrorTable } from "rollup-kit-web";

export const BROKER_ERRORS: ErrorTable = {
  0x7000: { name: "InvalidInstruction", message: "The program did not understand the request." },
  0x7001: { name: "Unauthorized", message: "This key may not do that." },
  0x7002: { name: "Paused", message: "The program is paused. Cancelling, refunds and payouts still work." },
  0x7003: { name: "InvalidParameter", message: "A quantity, price or time is outside what the program accepts." },
  0x7004: { name: "WrongStatus", message: "The mandate is not in a state that allows this." },
  0x7005: { name: "MandateExpired", message: "The mandate has expired." },
  0x7006: { name: "MandateCancelled", message: "The mandate was cancelled." },
  0x7007: { name: "BlockTooLarge", message: "The block is larger than what is left to sell." },
  0x7008: { name: "AuctionOpen", message: "Too early: the auction is still taking bids or reveals." },
  0x7009: { name: "AuctionClosed", message: "The auction is not taking bids now." },
  0x700a: { name: "BelowMinimum", message: "The bid is below the minimum price or the minimum quantity." },
  0x700b: { name: "BookFull", message: "The auction already has sixteen bids." },
  0x700c: { name: "NotCleared", message: "The auction has not been cleared yet." },
  0x700d: { name: "SliceTooLarge", message: "The slice is larger than the mandate allows or than what is left." },
  0x700e: { name: "SliceTooSoon", message: "Too soon after the last slice." },
  0x700f: { name: "BadSwapProgram", message: "The route does not go through the allowed swap program." },
  0x7010: { name: "MinOutNotMet", message: "The swap paid less than the mandate's minimum price." },
  0x7011: { name: "StaleRef", message: "There is no recent reference price for this token." },
  0x7012: { name: "NothingToRefund", message: "There is nothing to refund for this bidder." },
  0x7013: { name: "ListingLive", message: "A block is still out in an auction." },
  0x7014: { name: "DuplicateBid", message: "This wallet already has a bid in this auction." },
  0x7015: { name: "BadReveal", message: "The reveal does not match the bid, or costs more than the bid locked." },
  0x7016: { name: "SliceMismatch", message: "The swap did not take exactly the slice." },
  0x7017: { name: "VaultTampered", message: "The swap tried to keep control of a vault." },
  0x7018: { name: "BookNotEmpty", message: "The auction still holds bids to refund." },
  0x7019: { name: "NotSealed", message: "The auction's book is not sealed yet, so it takes no bid." },
  0x701a: { name: "OverLock", message: "The bid costs more than the listing's fixed lock." },
  0x701b: { name: "NeedsPrivateBuild", message: "Rollup mode needs the program's private-rollup (per) build." },
  0x701c: { name: "PrivateCustodyDisabled", message: "Private token custody is disabled because balances can get stuck. Use a single-ledger deployment with commit and reveal." },
};

export const ERRORS: ErrorTable = { ...KIT_ERRORS, ...BROKER_ERRORS };

/** The sentence for a failed transaction (its error or its logs), or `null` when it is not one of the program's. */
export const explain = (failure: unknown): string | null => programError(failure, ERRORS)?.message ?? null;
