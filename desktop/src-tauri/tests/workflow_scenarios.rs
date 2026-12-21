//! Deterministic end-to-end agent scenarios. The fake driver records intended desktop
//! actions; the local HTTP fixture exercises the real provider, planner and safety path.
use openfall_desktop_lib::{
    agent::NativeAgent,
    core::{OpenfallCore, RecordingEventSink},
    driver::{fake::FakeDriver, OsDriver},
    keyring_store::MemorySecretStore,
    protocol::{A11yElement, Bounds, CommandKind, ExecutionMode, PerceptionScope},
};
use serde_json::{json, Value};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

struct Scenario {
    agent: Arc<NativeAgent>,
    driver: Arc<FakeDriver>,
    sink: Arc<RecordingEventSink>,
    prompts: Arc<Mutex<Vec<String>>>,
}

fn control(name: &str, role: &str, value: Option<&str>, index: usize) -> A11yElement {
    A11yElement {
        tag: String::new(),
        role: role.into(),
        name: name.into(),
        value: value.map(str::to_owned),
        bounds: Bounds {
            x: 50.0,
            y: 40.0 + 48.0 * index as f64,
            w: 240.0,
            h: 32.0,
        },
        enabled: true,
        focused: false,
        is_password: false,
        patterns: vec![if role == "textbox" { "value" } else { "invoke" }.into()],
    }
}

impl Scenario {
    async fn new(mode: ExecutionMode, controls: Vec<A11yElement>, plans: Vec<Value>) -> Self {
        let driver = Arc::new(FakeDriver::new());
        driver.set_raw_elements(controls);
        let sink = Arc::new(RecordingEventSink::default());
        let core = Arc::new(OpenfallCore::new(driver.clone(), sink.clone()));
        core.state.lock().unwrap().perception_scope = PerceptionScope::PrivateApp;
        core.select_private_target(driver.active_app_identity().unwrap())
            .unwrap();
        if mode != ExecutionMode::Drive {
            core.set_mode(mode, None).unwrap();
        }
        let agent = Arc::new(NativeAgent::new(
            core,
            Arc::new(MemorySecretStore::default()),
        ));
        let prompts = Arc::new(Mutex::new(Vec::new()));
        if !plans.is_empty() {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
            let recorded = prompts.clone();
            tokio::spawn(async move {
                for plan in plans {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let mut request = Vec::new();
                    let header_end = loop {
                        let mut buffer = [0; 4096];
                        let count = socket.read(&mut buffer).await.unwrap();
                        assert!(count > 0);
                        request.extend_from_slice(&buffer[..count]);
                        if let Some(offset) = request.windows(4).position(|s| s == b"\r\n\r\n") {
                            break offset + 4;
                        }
                    };
                    let length = String::from_utf8_lossy(&request[..header_end])
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .and_then(|value| value.trim().parse::<usize>().ok())
                        })
                        .unwrap();
                    while request.len() < header_end + length {
                        let mut buffer = [0; 4096];
                        let count = socket.read(&mut buffer).await.unwrap();
                        assert!(count > 0);
                        request.extend_from_slice(&buffer[..count]);
                    }
                    let body: Value =
                        serde_json::from_slice(&request[header_end..header_end + length]).unwrap();
                    let content = &body["messages"][1]["content"];
                    let prompt = content
                        .as_str()
                        .or_else(|| content[0]["text"].as_str())
                        .unwrap();
                    recorded.lock().unwrap().push(prompt.to_string());
                    let response =
                        json!({"choices":[{"message":{"content":plan.to_string()}}]}).to_string();
                    let header = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", response.len());
                    if socket.write_all(header.as_bytes()).await.is_ok() {
                        let _ = socket.write_all(response.as_bytes()).await;
                    }
                    let _ = socket.shutdown().await;
                }
            });
            let mut state = agent.core.state.lock().unwrap();
            state.provider = "custom".into();
            state.model = "workflow-test".into();
            state.custom_endpoint = Some(endpoint);
        }
        Self {
            agent,
            driver,
            sink,
            prompts,
        }
    }

    async fn wait_for(&self, status: &str) {
        tokio::time::timeout(Duration::from_secs(25), async {
            loop {
                if self.agent.core.state.lock().unwrap().status_state == status {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "expected {status}, state {:?}",
                self.agent.core.state.lock().unwrap().status_state
            )
        });
    }

    async fn request(&self, goal: &str) -> String {
        self.agent.send_text(goal.into()).unwrap();
        self.wait_for("idle").await;
        self.agent
            .core
            .state
            .lock()
            .unwrap()
            .active_step
            .clone()
            .unwrap_or_default()
    }
}

#[tokio::test]
async fn background_mail_draft_and_denied_send() {
    let scenario = Scenario::new(ExecutionMode::Background, vec![
        control("Recipient", "textbox", Some(""), 0), control("Subject", "textbox", Some(""), 1),
        control("Message", "textbox", Some(""), 2), control("Save draft", "button", None, 3),
        control("Send", "button", None, 4),
    ], vec![
        json!({"kind":"batch","actions":[
            {"command":{"kind":"set_value","target_tag":"#1","text":"test@example.invalid"},"label":"Enter recipient"},
            {"command":{"kind":"set_value","target_tag":"#2","text":"Project update"},"label":"Enter subject"},
            {"command":{"kind":"set_value","target_tag":"#3","text":"Hi, the prototype is ready for review."},"label":"Write message"}
        ]}),
        json!({"kind":"action","command":{"kind":"invoke","target_tag":"#4"},"label":"Save draft"}),
        json!({"kind":"done","text":"The draft is ready."}),
        json!({"kind":"action","command":{"kind":"invoke","target_tag":"#5"},"label":"Send the draft","confirm":true}),
    ]).await;
    let reply = scenario
        .request("Write an email with a project update and save it as a draft.")
        .await;
    assert_eq!(reply, "The draft is ready.");
    let actions = scenario.driver.executed_actions();
    assert_eq!(actions.len(), 4);
    assert!(actions
        .iter()
        .all(|(mode, _)| *mode == ExecutionMode::Background));
    assert_eq!(actions[0].1.text.as_deref(), Some("test@example.invalid"));
    assert_eq!(actions[1].1.text.as_deref(), Some("Project update"));
    assert_eq!(actions[3].1.target_tag.as_deref(), Some("#4"));
    scenario
        .agent
        .send_text("Send the draft now".into())
        .unwrap();
    scenario.wait_for("waiting_confirm").await;
    let id = scenario
        .agent
        .core
        .state
        .lock()
        .unwrap()
        .active_confirm_id
        .clone()
        .unwrap();
    scenario
        .agent
        .core
        .respond_confirm(id, false, None)
        .unwrap();
    scenario.wait_for("idle").await;
    assert_eq!(scenario.driver.executed_actions().len(), 4);
}

#[tokio::test]
async fn product_comparison_reads_accessible_values_without_mutation() {
    let scenario = Scenario::new(ExecutionMode::Guide, vec![
        control("Travel mug", "text", Some("350 ml, $18"), 0),
        control("Glass bottle", "text", Some("500 ml, $24"), 1),
    ], vec![json!({"kind":"done","text":"The travel mug is $6 cheaper. The glass bottle holds 150 ml more."})]).await;
    let answer = scenario
        .request("Compare the volume and price of these two products.")
        .await;
    assert!(answer.contains("$6 cheaper"));
    let prompt = &scenario.prompts.lock().unwrap()[0];
    assert!(prompt.contains("350 ml, $18") && prompt.contains("500 ml, $24"));
    assert!(scenario.driver.executed_actions().is_empty());
}

#[tokio::test]
async fn drive_copy_paste_requires_opt_in_and_yields_on_takeover() {
    let scenario = Scenario::new(ExecutionMode::Drive, vec![control("Canvas", "button", None, 0)], vec![
        json!({"kind":"batch","actions":[
            {"command":{"kind":"hotkey","keys":["ctrl","c"]},"label":"Copy selection"},
            {"command":{"kind":"hotkey","keys":["ctrl","v"]},"label":"Paste selection"}
        ]}),
        json!({"kind":"done","text":"The selection was pasted."}),
        json!({"kind":"action","command":{"kind":"invoke","target_tag":"#1"},"label":"Select canvas"}),
    ]).await;
    assert!(scenario
        .agent
        .core
        .set_mode(ExecutionMode::Drive, None)
        .is_err());
    scenario
        .agent
        .core
        .set_mode(ExecutionMode::Drive, Some(true))
        .unwrap();
    assert_eq!(
        scenario
            .request("Copy the selected image and paste it on the canvas.")
            .await,
        "The selection was pasted."
    );
    let actions = scenario.driver.executed_actions();
    assert_eq!(
        actions
            .iter()
            .map(|(_, action)| action.kind)
            .collect::<Vec<_>>(),
        vec![CommandKind::Hotkey, CommandKind::Hotkey]
    );
    assert_eq!(
        actions[1].1.keys.as_ref().unwrap(),
        &vec!["ctrl".to_string(), "v".to_string()]
    );
    scenario.driver.hold_key("ctrl");
    scenario.driver.set_human_takeover(true);
    scenario
        .agent
        .send_text("Select the canvas again".into())
        .unwrap();
    scenario.wait_for("paused_human").await;
    assert_eq!(scenario.driver.executed_actions().len(), 2);
    assert!(scenario.driver.held_keys().is_empty());
}

#[tokio::test]
async fn guide_highlights_a_named_control_without_clicking() {
    let scenario = Scenario::new(
        ExecutionMode::Guide,
        vec![control("Search settings", "button", None, 0)],
        vec![],
    )
    .await;
    let answer = scenario.request("Point to Search settings").await;
    assert!(answer.contains("Search settings"));
    assert!(scenario.driver.executed_actions().is_empty());
    let events = scenario.sink.events.lock().unwrap();
    assert!(events
        .iter()
        .any(|(event, payload)| event == "openfall://guide"
            && payload["annotations"][0]["target_tag"] == "#1"));
}

#[tokio::test]
async fn dry_run_website_request_never_opens_a_browser() {
    let scenario = Scenario::new(ExecutionMode::DryRun, vec![], vec![]).await;
    let reply = scenario.request("Open LinkedIn").await;
    assert!(reply.contains("Previewed") && reply.contains("linkedin.com"));
    assert!(scenario.driver.executed_actions().is_empty());
}

#[tokio::test]
async fn creative_haiku_followup_preserves_conversation() {
    let scenario = Scenario::new(ExecutionMode::Background, vec![], vec![
        json!({"kind":"done","text":"Soft rain on the roof\nQuiet rivers greet the dawn\nSpring wakes in the leaves"}),
        json!({"kind":"done","text":"I gave it a calmer ending."}),
    ]).await;
    let first = scenario.request("Write a haiku about spring rain.").await;
    assert_eq!(first.lines().count(), 3);
    let second = scenario.request("Make the ending calmer.").await;
    assert_eq!(second, "I gave it a calmer ending.");
    assert!(scenario.prompts.lock().unwrap()[1].contains("Soft rain on the roof"));
    assert!(scenario.driver.executed_actions().is_empty());
}
