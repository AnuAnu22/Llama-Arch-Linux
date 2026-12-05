//! Server-Sent-Events reader for the managed llama server.

/// A single server-sent event: the field map plus the data lines joined by
/// newlines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerEvent {
    pub event: String,
    pub data: String,
}

/// Parses an SSE byte stream into events. Multi-line `data` fields are joined
/// with newlines; the `event:` field names the event type; dispatch is by
/// caller.
pub fn parse_events(bytes: &[u8]) -> Vec<ServerEvent> {
    let text = String::from_utf8_lossy(bytes);
    let mut events = Vec::new();
    let mut event_type = String::new();
    let mut data_lines: Vec<String> = Vec::new();
    let mut has_data = false;

    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if let Some(field_value) = line.strip_prefix("event:") {
            event_type = field_value.trim().to_string();
            continue;
        }
        if let Some(field_value) = line.strip_prefix("data:") {
            data_lines.push(
                field_value
                    .strip_prefix(' ')
                    .unwrap_or(field_value)
                    .to_string(),
            );
            has_data = true;
            continue;
        }
        if line.is_empty() {
            if has_data {
                let event = ServerEvent {
                    event: event_type.clone(),
                    data: data_lines.join("\n"),
                };
                event_type.clear();
                data_lines.clear();
                has_data = false;
                events.push(event);
            }
            continue;
        }
    }

    if has_data {
        events.push(ServerEvent {
            event: event_type.clone(),
            data: data_lines.join("\n"),
        });
    }

    events
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_single_event() {
        let bytes = b"event: message\ndata: hello\n\n";
        let events = parse_events(bytes);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event, "message");
        assert_eq!(events[0].data, "hello");
    }

    #[test]
    fn joins_multiline_data() {
        let bytes =
            b"event: download_progress\ndata: {\"progress\":{}}\ndata: {\"progress\":{}}\n\n";
        let events = parse_events(bytes);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event, "download_progress");
        assert_eq!(events[0].data, "{\"progress\":{}}\n{\"progress\":{}}");
    }

    #[test]
    fn ignores_lines_without_data() {
        let events = parse_events(b"event: ping\n\n");
        assert!(events.is_empty());
    }

    #[test]
    fn handles_crlf() {
        let events = parse_events(b"event: x\r\ndata: y\r\n\r\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event, "x");
        assert_eq!(events[0].data, "y");
    }
}
