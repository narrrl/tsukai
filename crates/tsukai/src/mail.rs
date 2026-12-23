//! Mail about what happened, over any SMTP server.

use std::time::Duration;

use anyhow::{Context, Result};
use chrono::{Local, Timelike};
use lettre::message::Mailbox;
use lettre::message::header::ContentType;
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use tsukai_core::store::{Event, EventKind};

use crate::app::{App, now};
use crate::config::{Digest, Mail, Security, Settings};

pub struct Mailer {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: Mailbox,
    to: Vec<Mailbox>,
}

impl Mailer {
    pub fn new(config: &Mail) -> Result<Self> {
        type Transport = AsyncSmtpTransport<Tokio1Executor>;
        let mut builder = match config.security {
            Security::Starttls => Transport::starttls_relay(&config.host)?,
            Security::Tls => Transport::relay(&config.host)?,
            Security::None => Transport::builder_dangerous(&config.host),
        }
        .timeout(Some(Duration::from_secs(30)));
        if let Some(port) = config.port {
            builder = builder.port(port);
        }
        if let Some(username) = &config.username {
            let file = config
                .password_file
                .as_ref()
                .context("mail.username needs mail.password_file")?;
            let password = std::fs::read_to_string(file)
                .with_context(|| format!("could not read {}", file.display()))?;
            builder = builder.credentials(Credentials::new(
                username.clone(),
                password.trim_end().to_owned(),
            ));
        }
        let mailbox = |address: &str| {
            address
                .parse::<Mailbox>()
                .with_context(|| format!("{address:?} is not a mail address"))
        };
        Ok(Self {
            transport: builder.build(),
            from: mailbox(&config.from)?,
            to: config
                .to
                .iter()
                .map(|address| mailbox(address))
                .collect::<Result<_>>()?,
        })
    }

    pub async fn send(&self, subject: &str, body: String) -> Result<()> {
        let mut message = Message::builder().from(self.from.clone()).subject(subject);
        for to in &self.to {
            message = message.to(to.clone());
        }
        let message = message.header(ContentType::TEXT_PLAIN).body(body)?;
        self.transport
            .send(message)
            .await
            .context("the mail server did not take the mail")?;
        Ok(())
    }
}

/// Whether an event is sent now, kept for the daily mail, or not sent.
#[derive(Debug, PartialEq, Eq)]
enum When {
    Now,
    Later,
    Never,
}

fn when(event: &Event, settings: &Settings, hour: u32) -> When {
    let news = matches!(event.kind, EventKind::Filed | EventKind::Info);
    match settings.digest {
        _ if !news => When::Now,
        Digest::Each => When::Now,
        Digest::Never => When::Never,
        // Within the hour, or late if the service was off then.
        Digest::Daily if hour == settings.digest_hour || now() - event.at > 86_400 => When::Now,
        Digest::Daily => When::Later,
    }
}

fn subject(events: &[&Event]) -> String {
    match events {
        [only] => {
            let line: String = only.text.chars().take(90).collect();
            line
        }
        _ => format!("{} updates", events.len()),
    }
}

/// Send what is due. Events stay unsent until the server took the mail.
pub async fn deliver(app: &App, mailer: Option<&Mailer>) -> Result<()> {
    let events = app.store.unmailed()?;
    if events.is_empty() {
        return Ok(());
    }
    let settings = app.settings()?;
    let hour = Local::now().hour();
    let ids = |events: &[&Event]| events.iter().map(|event| event.id).collect::<Vec<_>>();
    let Some(mailer) = mailer else {
        // Nobody wants a year of old news on the day mail is set up.
        app.store.mailed(&ids(&events.iter().collect::<Vec<_>>()))?;
        return Ok(());
    };
    let pick = |wanted: When| -> Vec<&Event> {
        events
            .iter()
            .filter(|event| when(event, &settings, hour) == wanted)
            .collect()
    };
    app.store.mailed(&ids(&pick(When::Never)))?;
    let due = pick(When::Now);
    if due.is_empty() {
        return Ok(());
    }
    let body = due
        .iter()
        .map(|event| event.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    mailer.send(&subject(&due), body).await?;
    app.store.mailed(&ids(&due))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: EventKind, at: i64) -> Event {
        Event {
            id: 1,
            at,
            kind,
            series_id: None,
            text: "Harbor S03E12".into(),
        }
    }

    #[test]
    fn news_can_wait_but_questions_cannot() {
        let daily = Settings {
            digest: Digest::Daily,
            digest_hour: 19,
            ..Settings::default()
        };
        let filed = event(EventKind::Filed, now());
        assert_eq!(when(&filed, &daily, 12), When::Later);
        assert_eq!(when(&filed, &daily, 19), When::Now);
        let missed = event(EventKind::Filed, now() - 90_000);
        assert_eq!(when(&missed, &daily, 12), When::Now);
        let question = event(EventKind::Question, now());
        assert_eq!(when(&question, &daily, 12), When::Now);
        let never = Settings {
            digest: Digest::Never,
            ..daily
        };
        assert_eq!(when(&filed, &never, 19), When::Never);
        assert_eq!(when(&question, &never, 12), When::Now);
    }

    /// A mail server that takes one mail and gives back what it was sent.
    #[tokio::test]
    async fn a_mail_reaches_the_server() {
        use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (read, mut write) = stream.into_split();
            let mut lines = BufReader::new(read).lines();
            write.write_all(b"220 test\r\n").await.unwrap();
            let (mut mail, mut data) = (String::new(), false);
            while let Some(line) = lines.next_line().await.unwrap() {
                let answer: &[u8] = if data {
                    mail.push_str(&line);
                    mail.push('\n');
                    if line != "." {
                        continue;
                    }
                    data = false;
                    b"250 ok\r\n"
                } else if line == "DATA" {
                    data = true;
                    b"354 go\r\n"
                } else {
                    b"250 ok\r\n"
                };
                write.write_all(answer).await.unwrap();
                if !mail.is_empty() {
                    return mail;
                }
            }
            mail
        });
        let mailer = Mailer::new(&Mail {
            host: "127.0.0.1".into(),
            port: Some(port),
            security: Security::None,
            username: None,
            password_file: None,
            from: "Tsukai <tsukai@example.org>".into(),
            to: vec!["me@example.org".into()],
        })
        .unwrap();
        mailer
            .send("Harbor S03E12", "It is in Drive.".into())
            .await
            .unwrap();
        let mail = server.await.unwrap();
        assert!(mail.contains("Subject: Harbor S03E12"), "{mail}");
        assert!(mail.contains("It is in Drive."), "{mail}");
    }
}
