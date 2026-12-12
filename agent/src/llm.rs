//! Claude Messages and Cloudflare Workers AI, behind the same validation rules.
//!
//! The model does three things and decides nothing. It turns the owner's
//! sentence into a form, which [`validate`] checks and the owner confirms;
//! it suggests one of three auction lengths, which
//! [`crate::rules::choose_preset`] checks; and it writes the reason shown
//! on a decision, which [`grounded`] checks so that every number in it is
//! one the rules actually used. It never sees a key and never signs.

use std::future::Future;

use anyhow::{anyhow, bail, Result};
use broker::state::{MAX_MANDATE_SECONDS, PX_SCALE};
use feed_kit::solana::{b58, pubkey, Pubkey};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::rules::{self, PRESETS};

/// Anything that completes a prompt.
pub trait Model: Send + Sync {
    fn complete(&self, system: &str, user: &str) -> impl Future<Output = Result<String>> + Send;
}

/// REST configuration shared by the API and the seller loop.
enum Provider {
    Claude(String),
    Cloudflare(String),
}

pub struct LanguageModel {
    http: reqwest::Client,
    provider: Provider,
    token: String,
}

pub const DEFAULT_MODEL: &str = "@cf/meta/llama-3.3-70b-instruct-fp8-fast";

impl LanguageModel {
    fn new(provider: Provider, token: &str) -> Result<Self> {
        if token.is_empty() {
            bail!("the language model token must not be empty");
        }
        Ok(Self {
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(std::time::Duration::from_secs(15))
                .build()?,
            provider,
            token: token.to_string(),
        })
    }

    pub fn from_env() -> Option<Result<Self>> {
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        if let Some(token) = var("ANTHROPIC_API_KEY") {
            let model = var("BROKER_MODEL").unwrap_or_else(|| "claude-haiku-5-5".to_string());
            return Some(Self::new(Provider::Claude(model), &token));
        }
        let (account, token) = (var("CLOUDFLARE_ACCOUNT_ID")?, var("CLOUDFLARE_AI_TOKEN")?);
        let model = var("BROKER_MODEL").unwrap_or_else(|| DEFAULT_MODEL.to_string());
        let url = format!("https://api.cloudflare.com/client/v4/accounts/{account}/ai/run/{model}");
        Some(Self::new(Provider::Cloudflare(url), &token))
    }

    fn request(&self, system: &str, user: &str) -> reqwest::RequestBuilder {
        let instruction = json!({"role": "user", "content": user});
        match &self.provider {
            Provider::Claude(model) => self.http.post("https://api.anthropic.com/v1/messages")
                .header("x-api-key", &self.token)
                .header("anthropic-version", "2023-06-01")
                .json(&json!({"model": model, "system": system, "messages": [instruction], "max_tokens": 1024})),
            Provider::Cloudflare(url) => self.http.post(url).bearer_auth(&self.token)
                .json(&json!({"messages": [{"role":"system","content":system}, instruction], "max_tokens":400, "temperature":0})),
        }
    }
}

fn claude_text(body: &Value) -> Result<String> {
    if body["stop_reason"] != "end_turn" {
        bail!("Claude did not complete its answer");
    }
    let text = body["content"].as_array().into_iter().flatten()
        .filter(|block| block["type"] == "text")
        .filter_map(|block| block["text"].as_str())
        .collect::<String>();
    if text.trim().is_empty() {
        bail!("Claude sent no text");
    }
    Ok(text)
}

/// The text of a Workers AI answer: `{"result": {"response": "..."},
/// "success": true}`.
pub fn workers_ai_text(body: &Value) -> Result<String> {
    if body["success"].as_bool() == Some(false) {
        let message = body["errors"][0]["message"].as_str().unwrap_or("no message");
        bail!("Workers AI refused the request: {message}");
    }
    body["result"]["response"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| anyhow!("Workers AI sent no text"))
}

impl Model for LanguageModel {
    async fn complete(&self, system: &str, user: &str) -> Result<String> {
        let response = self.request(system, user).send().await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|error| anyhow!("model request failed: {}", error.without_url()))?;
        let body: Value = response.json().await.map_err(|_| anyhow!("model answered without JSON"))?;
        match &self.provider {
            Provider::Claude(_) => claude_text(&body),
            Provider::Cloudflare(_) => workers_ai_text(&body),
        }
    }
}

/// A model for tests: answers with whatever its function returns.
pub struct Fake<F>(pub F);

impl<F: Fn(&str, &str) -> Result<String> + Send + Sync> Model for Fake<F> {
    async fn complete(&self, system: &str, user: &str) -> Result<String> {
        (self.0)(system, user)
    }
}

/// A fake that always says the same thing.
pub fn fixed(text: &str) -> Fake<impl Fn(&str, &str) -> Result<String> + Send + Sync> {
    let text = text.to_string();
    Fake(move |_: &str, _: &str| Ok(text.clone()))
}

/// What the model is asked to fill in from the owner's sentence. Amounts
/// are decimal strings in whole tokens and dollars, exactly as written.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Parsed {
    pub token: String,
    pub quantity: String,
    pub min_price: String,
    pub deadline_hours: Option<f64>,
    pub max_slice: Option<String>,
    pub min_gap_seconds: Option<u64>,
}

/// The mandate form the owner confirms and signs, in the program's units.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Form {
    pub mint: String,
    pub qty_total: u64,
    pub min_px: u64,
    pub max_slice_qty: u64,
    pub min_gap: u32,
    pub expiry: i64,
}

/// What is wrong with a parsed mandate, one entry per field.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Problem {
    /// Not a mint address, or the USDC mint itself.
    Token,
    /// Missing, zero, not a number, or finer than the token's decimals.
    Quantity,
    /// Missing, zero, not a number, or too small to express.
    MinPrice,
    /// Missing, in the past, shorter than the shortest auction or over 30 days.
    Deadline,
    /// Not a number, or larger than the quantity.
    MaxSlice,
    MinGap,
}

/// What the form needs to know about the token and the program.
#[derive(Clone, Copy, Debug)]
pub struct TokenInfo {
    pub decimals: u32,
    pub usdc_mint: Pubkey,
    /// `Config.reveal_secs` when bids are commit-and-reveal, else zero.
    pub reveal_secs: u32,
}

/// A slice is by default a twentieth of the mandate, a minute apart.
pub const DEFAULT_SLICE_DIVISOR: u64 = 20;
pub const DEFAULT_MIN_GAP: u32 = 60;

/// A plain decimal (`"1,250.5"`) as an integer scaled by `10^decimals`.
/// `None` for anything else: a sign, an exponent, more fractional digits
/// than `decimals` (nothing is rounded away silently), or too large.
pub fn scaled(text: &str, decimals: u32) -> Option<u128> {
    let text = text.trim();
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    if let Some((first, groups)) = whole.split_once(',') {
        if !(1..=3).contains(&first.len()) || groups.split(',').any(|group| group.len() != 3) {
            return None;
        }
    }
    let whole = whole.replace(',', "");
    if whole.is_empty() && fraction.is_empty() {
        return None;
    }
    if !whole.chars().chain(fraction.chars()).all(|c| c.is_ascii_digit()) {
        return None;
    }
    let fraction = fraction.trim_end_matches('0');
    if fraction.len() > decimals as usize {
        return None;
    }
    let mut value: u128 = 0;
    for digit in whole.bytes().chain(fraction.bytes()) {
        value = value.checked_mul(10)?.checked_add(u128::from(digit - b'0'))?;
    }
    value.checked_mul(10u128.checked_pow(decimals - fraction.len() as u32)?)
}

/// A price in dollars per whole token as the program's `min_px` (USDC atoms
/// per `PX_SCALE` token atoms), rounded up: the owner's minimum is never
/// lowered by rounding.
pub fn min_px(price: &str, decimals: u32) -> Option<u64> {
    // Dollars scaled by 1e12; USDC has 6 decimals.
    let price = scaled(price, 12)?;
    let numerator = price.checked_mul(1_000_000)?.checked_mul(u128::from(PX_SCALE))?;
    let denominator = 10u128.checked_pow(decimals + 12)?;
    u64::try_from(numerator.div_ceil(denominator)).ok().filter(|px| *px > 0)
}

/// The rules on a parsed mandate. The model's reading is only a
/// suggestion: this decides what reaches the form, and the owner confirms
/// the form before signing.
pub fn validate(parsed: &Parsed, token: &TokenInfo, now: i64) -> Result<Form, Vec<Problem>> {
    let mut problems = vec![];
    let mint = pubkey(parsed.token.trim()).ok().filter(|mint| *mint != token.usdc_mint);
    if mint.is_none() {
        problems.push(Problem::Token);
    }
    let qty_total = scaled(&parsed.quantity, token.decimals)
        .and_then(|atoms| u64::try_from(atoms).ok())
        .filter(|atoms| *atoms > 0);
    if qty_total.is_none() {
        problems.push(Problem::Quantity);
    }
    let px = min_px(&parsed.min_price, token.decimals);
    if px.is_none() {
        problems.push(Problem::MinPrice);
    }
    let expiry = parsed
        .deadline_hours
        .filter(|hours| hours.is_finite() && *hours > 0.0)
        .map(|hours| now.saturating_add((hours * 3600.0) as i64))
        .filter(|expiry| {
            expiry - now <= MAX_MANDATE_SECONDS
                && rules::choose_preset(None, now, *expiry, token.reveal_secs).is_some()
        });
    if expiry.is_none() {
        problems.push(Problem::Deadline);
    }
    let max_slice_qty = match (&parsed.max_slice, qty_total) {
        (None, Some(qty)) => Some((qty / DEFAULT_SLICE_DIVISOR).max(1)),
        (Some(text), Some(qty)) => scaled(text, token.decimals)
            .and_then(|atoms| u64::try_from(atoms).ok())
            .filter(|atoms| *atoms <= qty),
        // Reported as a quantity problem already.
        (_, None) => Some(0),
    };
    if max_slice_qty.is_none() {
        problems.push(Problem::MaxSlice);
    }
    let min_gap = u32::try_from(parsed.min_gap_seconds.unwrap_or(u64::from(DEFAULT_MIN_GAP))).ok();
    if min_gap.is_none() {
        problems.push(Problem::MinGap);
    }
    match (mint, qty_total, px, expiry, max_slice_qty, min_gap) {
        (Some(mint), Some(qty_total), Some(min_px), Some(expiry), Some(max_slice_qty), Some(min_gap))
            if problems.is_empty() =>
        {
            Ok(Form {
                mint: b58(&mint),
                qty_total,
                min_px,
                max_slice_qty,
                min_gap,
                expiry,
            })
        }
        _ => Err(problems),
    }
}

/// The first JSON object in a model's reply, which may wrap it in prose or
/// a code fence.
pub fn first_object(reply: &str) -> Option<Value> {
    let start = reply.find('{')?;
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (offset, c) in reply[start..].char_indices() {
        if in_string {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_string = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return serde_json::from_str(&reply[start..=start + offset]).ok();
                }
            }
            _ => {}
        }
    }
    None
}

const PARSE_SYSTEM: &str = "You read one instruction from the owner of a token position and \
fill in a form. Answer with one JSON object and nothing else, with these keys: \
\"token\" (the token's mint address exactly as given), \"quantity\" (how many tokens to sell, a \
plain decimal string), \"min_price\" (the lowest acceptable price in US dollars per token, a plain \
decimal string), \"deadline_hours\" (a number), and optionally \"max_slice\" (the largest single \
market sale in tokens, a plain decimal string) and \"min_gap_seconds\" (a whole number). Copy \
numbers as the owner wrote them. Leave a key out when the instruction does not say. Do not guess.";

/// The owner's sentence as a form, or what is wrong with it. `mint` is the
/// token the owner picked in the app; the sentence does not have to name it.
pub async fn parse_mandate(
    model: &impl Model,
    sentence: &str,
    mint: &str,
    token: &TokenInfo,
    now: i64,
) -> Result<Result<Form, Vec<Problem>>> {
    let user = format!("Token mint: {mint}\nInstruction: {sentence}");
    let reply = model.complete(PARSE_SYSTEM, &user).await?;
    let object = first_object(&reply).ok_or_else(|| anyhow!("the model did not answer with a form"))?;
    let mut parsed: Parsed = serde_json::from_value(normalise(object))
        .map_err(|_| anyhow!("the model's form has a field of the wrong type"))?;
    // The token is the one the owner picked, whatever the model copied.
    parsed.token = mint.to_string();
    Ok(validate(&parsed, token, now))
}

/// Models write numbers where strings were asked for; accept both.
fn normalise(mut object: Value) -> Value {
    for key in ["token", "quantity", "min_price", "max_slice"] {
        if let Some(number) = object.get(key).filter(|v| v.is_number()).map(Value::to_string) {
            object[key] = Value::String(number);
        }
    }
    for key in ["deadline_hours", "min_gap_seconds", "max_slice"] {
        if object.get(key).is_some_and(Value::is_null) {
            object.as_object_mut().map(|map| map.remove(key));
        }
    }
    object
}

const PRESET_SYSTEM: &str = "You choose how long a sealed-bid auction for a block of a thinly \
traded token stays open. Answer with one number only: 5, 15 or 60 (minutes). Shorter suits a small \
block and an active market; longer gives buyers time when the block is large against the market.";

/// The model's pick among the presets, if it named one. The caller passes
/// it through [`rules::choose_preset`], which has the last word.
pub async fn pick_preset(model: &impl Model, facts: &[(&str, String)]) -> Option<i64> {
    let reply = model.complete(PRESET_SYSTEM, &fact_sheet(facts)).await.ok()?;
    numbers_in(&reply)
        .first()
        .and_then(|number| number.parse::<i64>().ok())
        .filter(|minutes| PRESETS.contains(minutes))
}

fn fact_sheet(facts: &[(&str, String)]) -> String {
    facts
        .iter()
        .map(|(label, value)| format!("{label}: {value}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Every number written in `text`, without thousands separators and
/// without a trailing full stop: `"1,250.50 tokens in 5 minutes."` gives
/// `["1250.50", "5"]`.
pub fn numbers_in(text: &str) -> Vec<String> {
    let mut numbers = vec![];
    let mut current = String::new();
    let chars: Vec<char> = text.chars().collect();
    for (index, &c) in chars.iter().enumerate() {
        let next_is_digit = chars.get(index + 1).is_some_and(char::is_ascii_digit);
        if c.is_ascii_digit() {
            current.push(c);
        } else if (c == '.' || c == ',') && !current.is_empty() && next_is_digit {
            if c == '.' {
                current.push(c);
            }
        } else if !current.is_empty() {
            numbers.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        numbers.push(current);
    }
    numbers
}

fn same_number(a: &str, b: &str) -> bool {
    fn normalized(text: &str) -> (&str, &str) {
        let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
        (whole.trim_start_matches('0'), fraction.trim_end_matches('0'))
    }
    normalized(a) == normalized(b)
}

/// True when every number in `text` also appears in one of `sources`: the
/// model may choose the words, not the figures.
pub fn grounded(text: &str, sources: &[&str]) -> bool {
    let allowed: Vec<String> = sources.iter().flat_map(|source| numbers_in(source)).collect();
    numbers_in(text)
        .iter()
        .all(|number| allowed.iter().any(|fact| same_number(number, fact)))
}

const REASON_SYSTEM: &str = "You explain one decision of a selling agent to the owner of the \
tokens, in one short paragraph of plain words. Use only the facts given. Every number you write \
must appear in the facts exactly. Do not add advice, promises or predictions.";

/// The sentence the rules themselves can always write.
pub fn plain_reason(rule: &str, facts: &[(&str, String)]) -> String {
    let facts = facts
        .iter()
        .map(|(label, value)| format!("{label} {value}"))
        .collect::<Vec<_>>()
        .join("; ");
    if facts.is_empty() {
        format!("{rule}.")
    } else {
        format!("{rule}. {facts}.")
    }
}

/// The reason shown on a decision: the model's paragraph when it is
/// grounded in the facts, otherwise (no model, an error, an invented
/// number, an empty or very long answer) the rule's own sentence.
pub async fn reason(model: Option<&impl Model>, rule: &str, facts: &[(&str, String)]) -> String {
    let plain = plain_reason(rule, facts);
    let Some(model) = model else { return plain };
    let user = format!("Rule applied: {rule}\nFacts:\n{}", fact_sheet(facts));
    match model.complete(REASON_SYSTEM, &user).await {
        // The rule and the fact sheet are the agent's own words: a figure
        // found in neither is the model's invention.
        Ok(text) if !text.trim().is_empty() && text.len() <= 900 && grounded(&text, &[&user]) => {
            text.trim().to_string()
        }
        _ => plain,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;
    const MINT: &str = "So11111111111111111111111111111111111111112";
    const USDC: &str = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";

    fn info() -> TokenInfo {
        TokenInfo {
            decimals: 9,
            usdc_mint: pubkey(USDC).unwrap(),
            reveal_secs: 0,
        }
    }

    fn parsed() -> Parsed {
        Parsed {
            token: MINT.into(),
            quantity: "50,000".into(),
            min_price: "0.012".into(),
            deadline_hours: Some(72.0),
            max_slice: Some("2000".into()),
            min_gap_seconds: Some(120),
        }
    }

    #[test]
    fn decimals_become_atoms_exactly_or_not_at_all() {
        assert_eq!(scaled("50,000", 9), Some(50_000_000_000_000));
        assert_eq!(scaled("0.5", 9), Some(500_000_000));
        assert_eq!(scaled(".5", 6), Some(500_000));
        assert_eq!(scaled("7.", 2), Some(700));
        assert_eq!(scaled("1.230", 2), Some(123), "trailing zeros are not precision");
        assert_eq!(scaled("0.000000001", 9), Some(1));
        // One digit finer than the token has: refused, not rounded.
        assert_eq!(scaled("0.0000000001", 9), None);
        for bad in ["", ".", "-1", "1e9", "1.2.3", "12abc", "0,5", "1,2,3", "_5", "$5", "five", " "] {
            assert_eq!(scaled(bad, 9), None, "{bad:?}");
        }
        assert_eq!(scaled("340282366920938463463374607431768211456", 0), None);
    }

    #[test]
    fn a_dollar_price_becomes_the_program_price_rounded_up() {
        // One dollar for a 9-decimal token is 1,000,000 USDC atoms per 1e9.
        assert_eq!(min_px("1", 9), Some(1_000_000));
        assert_eq!(min_px("0.012", 9), Some(12_000));
        // A 6-decimal token: 1e9 atoms are 1,000 tokens.
        assert_eq!(min_px("0.012", 6), Some(12_000_000));
        // Finer than an atom rounds up, so the minimum never drops.
        assert_eq!(min_px("0.0000015", 9), Some(2));
        assert_eq!(min_px("0.0000000001", 9), Some(1));
        assert_eq!(min_px("0", 9), None);
        assert_eq!(min_px("-1", 9), None);
        assert_eq!(min_px("", 9), None);
        assert_eq!(min_px("99999999999999999999", 0), None, "does not fit");
    }

    #[test]
    fn a_complete_sentence_becomes_the_form_the_owner_signs() {
        let form = validate(&parsed(), &info(), NOW).unwrap();
        assert_eq!(
            form,
            Form {
                mint: MINT.into(),
                qty_total: 50_000_000_000_000,
                min_px: 12_000,
                max_slice_qty: 2_000_000_000_000,
                min_gap: 120,
                expiry: NOW + 72 * 3600,
            }
        );
    }

    #[test]
    fn what_the_sentence_leaves_out_gets_a_cautious_default() {
        let mut p = parsed();
        p.max_slice = None;
        p.min_gap_seconds = None;
        let form = validate(&p, &info(), NOW).unwrap();
        assert_eq!(form.max_slice_qty, form.qty_total / 20);
        assert_eq!(form.min_gap, 60);
        // "No slices" is a choice the owner can make.
        p.max_slice = Some("0".into());
        assert_eq!(validate(&p, &info(), NOW).unwrap().max_slice_qty, 0);
    }

    #[test]
    fn every_bad_field_is_named() {
        let check = |change: fn(&mut Parsed), expected: &[Problem]| {
            let mut p = parsed();
            change(&mut p);
            assert_eq!(validate(&p, &info(), NOW).unwrap_err(), expected);
        };
        check(|p| p.token = "bonk".into(), &[Problem::Token]);
        check(|p| p.token = USDC.into(), &[Problem::Token]);
        check(|p| p.quantity = "0".into(), &[Problem::Quantity]);
        check(|p| p.quantity = "a lot".into(), &[Problem::Quantity]);
        check(|p| p.quantity = "18446744074".into(), &[Problem::Quantity]);
        check(|p| p.min_price = "".into(), &[Problem::MinPrice]);
        check(|p| p.min_price = "free".into(), &[Problem::MinPrice]);
        check(|p| p.deadline_hours = None, &[Problem::Deadline]);
        check(|p| p.deadline_hours = Some(-1.0), &[Problem::Deadline]);
        check(|p| p.deadline_hours = Some(f64::NAN), &[Problem::Deadline]);
        // Thirty days is the program's limit; five minutes cannot hold an auction.
        check(|p| p.deadline_hours = Some(721.0), &[Problem::Deadline]);
        check(|p| p.deadline_hours = Some(0.08), &[Problem::Deadline]);
        check(|p| p.max_slice = Some("50001".into()), &[Problem::MaxSlice]);
        check(|p| p.max_slice = Some("many".into()), &[Problem::MaxSlice]);
        check(|p| p.min_gap_seconds = Some(u64::MAX), &[Problem::MinGap]);
        check(
            |p| {
                p.token.clear();
                p.quantity.clear();
                p.min_price.clear();
                p.deadline_hours = None;
            },
            &[Problem::Token, Problem::Quantity, Problem::MinPrice, Problem::Deadline],
        );
        // Exactly thirty days is allowed.
        let mut p = parsed();
        p.deadline_hours = Some(720.0);
        assert!(validate(&p, &info(), NOW).is_ok());
    }

    #[tokio::test]
    async fn the_model_reads_the_sentence_and_the_rules_check_the_form() {
        let model = fixed(
            "Here is the form:\n```json\n{\"token\": \"whatever\", \"quantity\": \"50,000\", \
             \"min_price\": 0.012, \"deadline_hours\": 72, \"max_slice\": null}\n```",
        );
        let form = parse_mandate(&model, "sell 50,000 over three days, not under 1.2 cents", MINT, &info(), NOW)
            .await
            .unwrap()
            .unwrap();
        // The token is the one the owner picked, not what the model wrote.
        assert_eq!(form.mint, MINT);
        assert_eq!((form.qty_total, form.min_px), (50_000_000_000_000, 12_000));
        assert_eq!(form.expiry, NOW + 72 * 3600);
        assert_eq!(form.max_slice_qty, form.qty_total / 20);
    }

    #[tokio::test]
    async fn a_model_that_invents_or_omits_fields_cannot_get_past_the_rules() {
        // A negative price, a quantity in words, no deadline.
        let model = fixed(r#"{"quantity": "all of it", "min_price": "-3"}"#);
        let problems = parse_mandate(&model, "dump it", MINT, &info(), NOW).await.unwrap().unwrap_err();
        assert_eq!(problems, [Problem::Quantity, Problem::MinPrice, Problem::Deadline]);
        // Not a form at all.
        let model = fixed("I cannot help with that.");
        assert!(parse_mandate(&model, "x", MINT, &info(), NOW).await.is_err());
        let model = fixed(r#"{"quantity": ["1"], "min_price": "1"}"#);
        assert!(parse_mandate(&model, "x", MINT, &info(), NOW).await.is_err());
        // The model is down.
        let model = Fake(|_: &str, _: &str| Err(anyhow!("timeout")));
        assert!(parse_mandate(&model, "x", MINT, &info(), NOW).await.is_err());
    }

    #[tokio::test]
    async fn the_model_is_told_the_mint_and_the_sentence_and_nothing_else() {
        let model = Fake(|system: &str, user: &str| {
            assert!(system.contains("Do not guess"));
            assert_eq!(user, format!("Token mint: {MINT}\nInstruction: sell 10 above $2 by tomorrow"));
            Ok(r#"{"quantity": "10", "min_price": "2", "deadline_hours": 24}"#.to_string())
        });
        assert!(parse_mandate(&model, "sell 10 above $2 by tomorrow", MINT, &info(), NOW).await.unwrap().is_ok());
    }

    #[test]
    fn the_first_object_is_found_inside_prose_and_fences() {
        assert_eq!(first_object(r#"{"a": 1}"#), Some(json!({"a": 1})));
        assert_eq!(first_object("Sure!\n```json\n{\"a\": {\"b\": \"}\"}}\n``` done"), Some(json!({"a": {"b": "}"}})));
        assert_eq!(first_object(r#"x {"a": "q\"{"} y {"b": 2}"#), Some(json!({"a": "q\"{"})));
        assert_eq!(first_object("no json here"), None);
        assert_eq!(first_object("{ unterminated"), None);
        assert_eq!(first_object("{not json}"), None);
    }

    #[tokio::test]
    async fn the_model_may_only_pick_one_of_the_three_presets() {
        let facts = [("block", "400 tokens".to_string())];
        assert_eq!(pick_preset(&fixed("60"), &facts).await, Some(60));
        assert_eq!(pick_preset(&fixed("I suggest 15 minutes."), &facts).await, Some(15));
        assert_eq!(pick_preset(&fixed("30"), &facts).await, None);
        assert_eq!(pick_preset(&fixed("as long as possible"), &facts).await, None);
        let down = Fake(|_: &str, _: &str| Err(anyhow!("down")));
        assert_eq!(pick_preset(&down, &facts).await, None);
        // Whatever it says, the rules have the last word: an hour does not
        // fit a mandate with twenty minutes left.
        let pick = pick_preset(&fixed("60"), &facts).await;
        assert_eq!(rules::choose_preset(pick, NOW, NOW + 20 * 60, 0), Some(15));
    }

    #[test]
    fn numbers_are_read_the_way_people_write_them() {
        assert_eq!(numbers_in("Sold 1,250.50 tokens in 5 minutes."), ["1250.50", "5"]);
        assert_eq!(numbers_in("at 0.80, then 49.75 bps; 10%"), ["0.80", "49.75", "10"]);
        assert_eq!(numbers_in("no figures"), Vec::<String>::new());
        assert!(!grounded("9,007,199,254,740,993", &["9007199254740992"]));
        assert_eq!(numbers_in("v2 of 3"), ["2", "3"]);
        assert_eq!(numbers_in("7"), ["7"]);
    }

    #[tokio::test]
    async fn a_reason_with_a_number_the_rules_did_not_use_is_replaced() {
        let facts = [
            ("slice", "30 tokens".to_string()),
            ("net buying in the last 5 minutes", "300 tokens".to_string()),
            ("price impact", "3 bps".to_string()),
        ];
        let rule = "Slice: a tenth of net buying, capped by the owner's maximum";
        let plain = plain_reason(rule, &facts);
        assert_eq!(
            plain,
            "Slice: a tenth of net buying, capped by the owner's maximum. slice 30 tokens; \
             net buying in the last 5 minutes 300 tokens; price impact 3 bps."
        );

        // Grounded: every figure is a fact (30.0 is 30).
        let good = "Buyers took 300 tokens over the last 5 minutes, so the agent sold 30.0 into that flow, moving the price about 3 bps.";
        assert_eq!(reason(Some(&fixed(good)), rule, &facts).await, good);
        // An invented figure, however plausible.
        let invented = "The agent sold 30 tokens, which should raise about $24.";
        assert_eq!(reason(Some(&fixed(invented)), rule, &facts).await, plain);
        // Empty, too long, failing, or no model at all.
        assert_eq!(reason(Some(&fixed("  ")), rule, &facts).await, plain);
        assert_eq!(reason(Some(&fixed(&"word ".repeat(200))), rule, &facts).await, plain);
        let down = Fake(|_: &str, _: &str| Err(anyhow!("down")));
        assert_eq!(reason(Some(&down), rule, &facts).await, plain);
        assert_eq!(reason(None::<&LanguageModel>, rule, &facts).await, plain);
        assert_eq!(plain_reason("Wait", &[]), "Wait.");
    }

    #[test]
    fn a_workers_ai_answer_is_read_and_a_refusal_is_an_error() {
        // The documented response shape, written by hand: no key exists to
        // record a real one.
        let body = json!({"result": {"response": "15"}, "success": true, "errors": [], "messages": []});
        assert_eq!(workers_ai_text(&body).unwrap(), "15");
        let refused = json!({"result": null, "success": false, "errors": [{"code": 10000, "message": "Authentication error"}]});
        assert!(workers_ai_text(&refused).unwrap_err().to_string().contains("Authentication error"));
        assert!(workers_ai_text(&json!({"result": {}})).is_err());
        assert!(LanguageModel::new(Provider::Cloudflare("account".into()), "").is_err());
    }

    #[test]
    fn claude_receives_only_the_prompt_and_must_finish_its_reply() {
        let model = LanguageModel::new(Provider::Claude("claude-test".into()), "test-token").unwrap();
        let req = model.request("rules", "sell").build().unwrap();
        assert_eq!(req.url().as_str(), "https://api.anthropic.com/v1/messages");
        assert_eq!(req.headers()["x-api-key"], "test-token");
        assert_eq!(req.headers()["anthropic-version"], "2023-06-01");
        let body: Value = serde_json::from_slice(req.body().unwrap().as_bytes().unwrap()).unwrap();
        assert_eq!(body, json!({"model":"claude-test","system":"rules","messages":[{"role":"user","content":"sell"}],"max_tokens":1024}));
        let mut answer = json!({"stop_reason":"end_turn","content":[{"type":"thinking","thinking":"ignored"},{"type":"text","text":"15"}]});
        assert_eq!(claude_text(&answer).unwrap(), "15");
        answer["stop_reason"] = json!("max_tokens");
        assert!(claude_text(&answer).is_err());
        assert!(claude_text(&json!({"stop_reason":"end_turn","content":[]})).is_err());
    }
}
