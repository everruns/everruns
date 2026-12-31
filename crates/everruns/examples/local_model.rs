//! Run an agent on a model served from your own machine, with no API key.
//!
//! Works with any server that speaks the OpenAI Chat Completions API. The
//! defaults match Ollama:
//!
//! ```text
//! ollama pull qwen3.5:4b
//! OLLAMA_CONTEXT_LENGTH=16384 ollama serve
//! cargo run -p everruns --features openai --example local_model
//! ```
//!
//! For vLLM, LM Studio or llama.cpp, set `LOCAL_BASE_URL` (such as
//! `http://127.0.0.1:8000/v1`) and `LOCAL_MODEL`. Use the IP address: the HTTP client
//! refuses host names that resolve to a private address, `localhost` included.

use everruns::{Agent, Engine, OpenAI, OpenAIApi};

/// Return how many copies of a book are on the shelf.
#[everruns::tool]
async fn copies_in_stock(title: String) -> Result<u32, String> {
    match title.to_lowercase().as_str() {
        "dune" => Ok(3),
        "solaris" => Ok(0),
        _ => Err(format!("no book titled {title}")),
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let base_url =
        std::env::var("LOCAL_BASE_URL").unwrap_or_else(|_| "http://127.0.0.1:11434/v1".into());
    let model = std::env::var("LOCAL_MODEL").unwrap_or_else(|_| "qwen3.5:4b".into());
    println!("{model} at {base_url}");

    // Local servers ignore the key, but the driver always sends one.
    let provider = OpenAI::new("local")
        .api(OpenAIApi::ChatCompletions)
        .base_url(base_url);
    let agent = Agent::builder()
        .name("bookshop")
        .instructions("Answer stock questions with copies_in_stock. Be terse.")
        .provider(provider)
        .model(model)
        .tool(copies_in_stock())
        .build()?;

    let turn = Engine::new()
        .create(agent)
        .run("How many copies of Dune and Solaris do we have?")
        .await?;
    println!("{}", turn.response);
    println!("tool calls: {}", turn.tool_calls);
    if !turn.success {
        return Err(format!("turn failed: {}", turn.error.unwrap_or_default()).into());
    }
    Ok(())
}
