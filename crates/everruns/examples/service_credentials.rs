//! Application-owned Browserless credentials; real native tools.
//! cargo run -p everruns --features openai,browserless --example service_credentials -- [TASK]
use everruns::{Agent, Engine, Model, OpenAI, services::ApiKey};
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let agent = Agent::builder()
        .instructions("Use the browser tools to complete the request. Never print credentials. Release browsers after finishing, including after a tool failure.")
        .model(Model::new("gpt-6.2-sol", OpenAI::from_env()?))
        .browserless(ApiKey::new(std::env::var("BROWSERLESS_API_TOKEN")?))
        .build()?;
    let session = Engine::new().create(agent);
    let task = std::env::args().nth(1).unwrap_or_else(|| {
        "Open https://example.com, report the title, and close the browser.".into()
    });
    let turn = session.run(task).await?;
    if !turn.success {
        return Err(format!("Agent failed: {:?}", turn.error).into());
    }
    println!("{}", turn.response);
    Ok(())
}
