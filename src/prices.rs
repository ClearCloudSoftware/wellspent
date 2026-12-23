//! What tokens cost at Anthropic's API list prices.

use crate::claude_code::Usage;

/// Dollars per million tokens: input, cache reads, output.
///
/// From https://platform.claude.com/docs/en/about-claude/pricing, checked on 2026-12-23.
/// When the price of a listed model changes, pass in the day of use and keep the old price for earlier days,
/// because recent months are recomputed on every run.
fn price(model: &str, prompt_tokens: u64) -> Option<(f64, f64, f64)> {
    Some(match model {
        "claude-fable-5-2" | "claude-mythos-5-2" => (8.0, 0.20, 40.0),
        "claude-fable-5-1" | "claude-mythos-5-1" => (10.0, 0.25, 50.0),
        "claude-fable-5" | "claude-mythos-5" => (10.0, 1.00, 50.0),
        "claude-opus-5-6" | "claude-opus-5-5" => (4.0, 0.20, 20.0),
        "claude-opus-5" | "claude-opus-4-8" | "claude-opus-4-7" | "claude-opus-4-6" | "claude-opus-4-5" => {
            (5.0, 0.50, 25.0)
        }
        "claude-opus-4-1" | "claude-opus-4" => (15.0, 1.50, 75.0),
        "claude-sonnet-5-6" | "claude-sonnet-5-5" => (2.0, 0.10, 10.0),
        "claude-sonnet-5" => (2.0, 0.20, 10.0),
        "claude-sonnet-4-6" | "claude-sonnet-4-5" | "claude-sonnet-4" => (3.0, 0.30, 15.0),
        "claude-haiku-5-5" if prompt_tokens > 100_000 => (0.50, 0.05, 2.50),
        "claude-haiku-5-5" => (0.10, 0.01, 0.50),
        "claude-haiku-4-5" => (1.0, 0.10, 5.0),
        _ => return None,
    })
}

/// The API list price of one call in dollars, or `None` for a model without a known price.
pub fn cost(model: &str, usage: &Usage) -> Option<f64> {
    let (write_5m, write_1h) = usage.cache_writes();
    let prompt_tokens = usage.input_tokens + usage.cache_read_input_tokens + write_5m + write_1h;
    let (input, cache_read, output) = price(undated(model), prompt_tokens)?;
    let dollars = (usage.input_tokens as f64 * input
        + write_5m as f64 * input * 1.25
        + write_1h as f64 * input * 2.0
        + usage.cache_read_input_tokens as f64 * cache_read
        + usage.output_tokens as f64 * output)
        / 1e6;
    let fast_mode = if usage.speed.as_deref() == Some("fast") { 2.0 } else { 1.0 };
    let us_only = if usage.inference_geo.as_deref() == Some("us") { 1.1 } else { 1.0 };
    Some(dollars * fast_mode * us_only)
}

/// Drops the release date some model names end in, as in `claude-haiku-4-5-20251001`.
fn undated(model: &str) -> &str {
    match model.rsplit_once('-') {
        Some((name, date)) if date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => model,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn dollars(model: &str, usage: serde_json::Value) -> Option<f64> {
        cost(model, &serde_json::from_value(usage).unwrap()).map(|d| (d * 1e4).round() / 1e4)
    }

    #[test]
    fn prices_each_kind_of_token() {
        let usage = json!({
            "input_tokens": 1_000_000, "output_tokens": 1_000_000, "cache_read_input_tokens": 1_000_000,
            "cache_creation_input_tokens": 2_000_000,
            "cache_creation": {"ephemeral_5m_input_tokens": 1_000_000, "ephemeral_1h_input_tokens": 1_000_000}
        });
        // Opus 5.5: $4 input, $20 output, $0.20 cache read, $5 five-minute write, $8 one-hour write.
        assert_eq!(dollars("claude-opus-5-5", usage), Some(37.2));
    }

    #[test]
    fn cache_writes_without_a_breakdown_cost_the_five_minute_price() {
        let usage = json!({"cache_creation_input_tokens": 1_000_000});
        assert_eq!(dollars("claude-opus-5-5", usage), Some(5.0));
    }

    #[test]
    fn haiku_costs_more_once_the_prompt_passes_100k_tokens() {
        let at = json!({"input_tokens": 1, "cache_read_input_tokens": 99_999, "output_tokens": 1_000_000});
        let over = json!({"input_tokens": 2, "cache_read_input_tokens": 99_999, "output_tokens": 1_000_000});
        assert_eq!(dollars("claude-haiku-5-5", at), Some(0.501));
        assert_eq!(dollars("claude-haiku-5-5", over), Some(2.505));
    }

    #[test]
    fn fast_mode_and_us_only_processing_cost_extra() {
        let fast = json!({"output_tokens": 1_000_000, "speed": "fast"});
        let us_only = json!({"output_tokens": 1_000_000, "inference_geo": "us"});
        assert_eq!(dollars("claude-opus-5-5", fast), Some(40.0));
        assert_eq!(dollars("claude-opus-5-5", us_only), Some(22.0));
    }

    #[test]
    fn knows_dated_model_names_but_does_not_guess_unknown_ones() {
        let usage = json!({"output_tokens": 1_000_000});
        assert_eq!(dollars("claude-haiku-4-5-20251001", usage.clone()), Some(5.0));
        assert_eq!(dollars("qwen3-coder:30b", usage), None);
    }
}
