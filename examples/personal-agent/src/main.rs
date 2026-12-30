//! A personal agent in the terminal; see README.md.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use everruns::permissions::{
    Answer, Approver, PermissionDetail, PermissionRequest, PermissionScope, async_trait,
};
use everruns::{Engine, Model, OpenAI, SessionId, ToolCall};
use everruns_example_demo as demo;
use everruns_personal_agent::{Chat, MODEL, Person, agent_for};
use tokio::io::{AsyncBufReadExt, BufReader, Lines, Stdin};
use tokio::sync::Mutex;

type Failure = Box<dyn std::error::Error>;

/// The keyboard, shared by the chat and by the questions the agent asks.
#[derive(Clone)]
struct Keyboard(Arc<Mutex<Lines<BufReader<Stdin>>>>);

impl Keyboard {
    async fn line(&self) -> io::Result<Option<String>> {
        self.0.lock().await.next_line().await
    }
}

#[async_trait]
impl Approver for Keyboard {
    async fn ask(&self, _: SessionId, request: &PermissionRequest, _: &ToolCall) -> Answer {
        // The chat prints the call itself; let it finish its lines first.
        tokio::time::sleep(Duration::from_millis(200)).await;
        println!("\n  The agent asks to: {}", request.title);
        if let Some(target) = &request.target {
            println!("    {}", target.id);
        }
        for detail in &request.details {
            if let PermissionDetail::Fields { fields } = detail {
                for field in fields {
                    println!("    {}: {}", field.label, field.value);
                }
            }
        }
        prompt("  Allow? [y/N] ");
        match self.line().await {
            Ok(Some(answer)) if matches!(answer.trim(), "y" | "yes") => {
                Answer::allow(PermissionScope::Once)
            }
            _ => Answer::deny_with("the person said no"),
        }
    }
}

struct App {
    engine: Engine,
    model: Model,
    people: PathBuf,
    plugins: PathBuf,
    keyboard: Keyboard,
    chats: BTreeMap<String, Chat>,
}

impl App {
    /// Everyone has a chat of their own, on an agent of their own.
    fn chat(&mut self, name: &str) -> Result<&mut Chat, Failure> {
        let key = name.to_lowercase();
        if self.chats.get(&key).is_some_and(Chat::outdated) {
            println!("\n  A new chat for {name}, with their plugins.");
            self.chats.remove(&key);
        }
        if !self.chats.contains_key(&key) {
            let person = Arc::new(Person::open(&self.people, name)?);
            let agent = agent_for(
                &person,
                self.model.clone(),
                &self.plugins,
                self.keyboard.clone(),
            )?;
            self.chats
                .insert(key.clone(), Chat::start(&self.engine, person, agent));
        }
        self.chats
            .get_mut(&key)
            .ok_or_else(|| "no such chat".into())
    }

    async fn say(&mut self, name: &str, message: &str) -> Result<(), Failure> {
        let chat = self.chat(name)?;
        chat.connect().await?;
        demo::run(&chat.session, message).await?;
        Ok(())
    }
}

#[tokio::main]
async fn main() -> Result<(), Failure> {
    let people = std::env::args().nth(1).unwrap_or_else(|| "people".into());
    let keyboard = Keyboard(Arc::new(Mutex::new(
        BufReader::new(tokio::io::stdin()).lines(),
    )));
    let mut app = App {
        engine: Engine::new(),
        // OPENAI_API_KEY, declared by the OpenAI driver itself.
        model: Model::new(MODEL, OpenAI::from_env()?),
        people: people.into(),
        plugins: concat!(env!("CARGO_MANIFEST_DIR"), "/plugins").into(),
        keyboard: keyboard.clone(),
        chats: BTreeMap::new(),
    };
    println!(
        "Type a message. /as <name> switches person, /run <schedule> runs one now, /quit ends."
    );
    let mut name = "Ann".to_owned();
    app.chat(&name)?;
    let mut checked = Utc::now();
    let mut clock = tokio::time::interval(Duration::from_secs(15));
    prompt(&format!("\n{name}> "));
    loop {
        tokio::select! {
            line = keyboard.line() => {
                let Some(line) = line? else { return Ok(()) };
                match line.trim().split_once(' ').unwrap_or((line.trim(), "")) {
                    ("", _) => {}
                    ("/quit", _) => return Ok(()),
                    ("/as", other) => match app.chat(other) {
                        Ok(chat) => name = chat.person.name.clone(),
                        Err(error) => println!("{error}"),
                    },
                    ("/run", schedule) => {
                        let setup = app.chat(&name)?.person.setup();
                        match setup.schedules.iter().find(|known| known.name == schedule) {
                            Some(schedule) => app.say(&name, &schedule.task).await?,
                            None => println!("{name} has no schedule called {schedule:?}"),
                        }
                    }
                    _ => app.say(&name, line.trim()).await?,
                }
                prompt(&format!("\n{name}> "));
            }
            _ = clock.tick() => {
                let now = Utc::now();
                let due: Vec<(String, String)> = app
                    .chats
                    .values()
                    .flat_map(|chat| {
                        chat.person
                            .setup()
                            .schedules
                            .into_iter()
                            .filter(|schedule| schedule.due(checked, now))
                            .map(|schedule| (chat.person.name.clone(), schedule.task))
                    })
                    .collect();
                checked = now;
                for (person, task) in due {
                    println!("\nScheduled for {person}");
                    app.say(&person, &task).await?;
                    prompt(&format!("\n{name}> "));
                }
            }
        }
    }
}

fn prompt(text: &str) {
    print!("{text}");
    let _ = io::stdout().flush();
}
