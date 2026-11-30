//! Policy for the free-form "custom serve arguments" setting.
//!
//! llama.cpp honors the last occurrence of a repeated flag, and the custom
//! tokens are appended after the app's own — so without this an entry like
//! `--host 0.0.0.0` would silently override the validated listen address.
//! The app owns the flags that define the bind, the auth key, and the
//! per-model preset, so those are reserved.
//!
//! Also provides redaction for the launch log: some llama.cpp flags take a
//! secret value, and the raw custom text is otherwise echoed verbatim.

/// Flags the app sets itself and refuses in custom arguments.
pub const RESERVED_FLAGS: &[&str] = &[
    "--host",
    "--port",
    "--api-key",
    "--api-key-file",
    "--models-preset",
    "--models-dir",
    "--ssl",
    "--ssl-key-file",
    "--ssl-cert-file",
    "--hf-token",
    "--ssl-key-pass",
];

/// Flags whose value must never be written to the log.
pub const SECRET_FLAGS: &[&str] = &[
    "--api-key",
    "--api-key-file",
    "--hf-token",
    "--ssl-key-file",
    "--ssl-key-pass",
];

/// Returns a user-facing error when `tokens` contains a reserved flag, or
/// `None` when the arguments are acceptable.
pub fn validate(tokens: &[String]) -> Option<String> {
    find_reserved_flag(tokens)
        .map(|flag| format!("{flag} is managed by Llama and can't be used in custom arguments."))
}

/// The first reserved flag present, matched as `--flag` or `--flag=value`
/// (case-insensitive).
pub fn find_reserved_flag(tokens: &[String]) -> Option<&'static str> {
    for token in tokens {
        for flag in RESERVED_FLAGS {
            if is_flag(token, flag) {
                return Some(flag);
            }
        }
    }
    None
}

/// Renders tokens for logging with secret-flag values replaced by `***` —
/// both the `--flag value` and `--flag=value` forms.
pub fn redact_for_log(tokens: &[String]) -> String {
    let mut output: Vec<String> = Vec::with_capacity(tokens.len());
    let mut redact_next = false;

    for token in tokens {
        if redact_next {
            output.push("***".to_string());
            redact_next = false;
            continue;
        }

        let secret = SECRET_FLAGS
            .iter()
            .copied()
            .find(|flag| is_flag(token, flag));
        let Some(secret) = secret else {
            output.push(token.clone());
            continue;
        };

        // "--flag=value" already carries the value; "--flag value" takes the
        // next token.
        if token.len() > secret.len() && token.as_bytes()[secret.len()] == b'=' {
            output.push(format!("{secret}=***"));
        } else {
            output.push(token.clone());
            redact_next = true;
        }
    }

    output.join(" ")
}

fn is_flag(token: &str, flag: &str) -> bool {
    token.eq_ignore_ascii_case(flag)
        || (token.len() > flag.len()
            && token[..flag.len()].eq_ignore_ascii_case(flag)
            && token.as_bytes()[flag.len()] == b'=')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(text: &str) -> Vec<String> {
        crate::tokenize(text).expect("tokenize")
    }

    #[test]
    fn reserved_flags_are_rejected() {
        for flag in ["--host", "--port", "--api-key", "--models-dir", "--ssl"] {
            let tokens = vec![flag.to_string(), "value".to_string()];
            let error = validate(&tokens).expect("should be rejected");
            assert!(error.contains(flag), "{error}");
        }
    }

    #[test]
    fn reserved_flag_equals_form_is_rejected_case_insensitively() {
        assert_eq!(
            find_reserved_flag(&t("--HOST=0.0.0.0")),
            Some("--host")
        );
    }

    #[test]
    fn ordinary_arguments_are_accepted() {
        assert_eq!(validate(&t("--threads 8 --flash-attn")), None);
        assert_eq!(find_reserved_flag(&t("--threads 8")), None);
    }

    #[test]
    fn redaction_handles_space_form() {
        assert_eq!(
            redact_for_log(&t("--threads 4 --api-key hunter2 --flash-attn")),
            "--threads 4 --api-key *** --flash-attn"
        );
    }

    #[test]
    fn redaction_handles_equals_form() {
        assert_eq!(
            redact_for_log(&t("--hf-token=secret --threads 4")),
            "--hf-token=*** --threads 4"
        );
    }

    #[test]
    fn redaction_keeps_non_secret_flags() {
        assert_eq!(
            redact_for_log(&t("--models-preset /tmp/x.ini")),
            "--models-preset /tmp/x.ini"
        );
    }

    #[test]
    fn redaction_never_leaks_a_secret_value() {
        let rendered = redact_for_log(&t(
            "--api-key-file /home/u/key --ssl-key-pass topsecret --hf-token abc",
        ));
        assert!(!rendered.contains("/home/u/key"));
        assert!(!rendered.contains("topsecret"));
        assert!(!rendered.contains("abc"));
    }
}
