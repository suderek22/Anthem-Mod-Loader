use anthem_plugin_sdk::{DESCRIPTOR_SIZE, Descriptor};
use serde_json::{Value, json};
use std::ffi::c_char;
use std::sync::{Mutex, OnceLock};

#[derive(Default)]
struct Calculator {
    display: String,
    previous: Option<f64>,
    operator: Option<char>,
    new_entry: bool,
    error: Option<String>,
}

impl Calculator {
    fn new() -> Self {
        Self {
            display: "0".into(),
            ..Self::default()
        }
    }

    fn press(&mut self, button: &str) -> Result<(), String> {
        if button == "clear" {
            *self = Self::new();
            return Ok(());
        }
        if button.len() == 1 && button.bytes().all(|byte| byte.is_ascii_digit()) || button == "." {
            if self.error.take().is_some() {
                *self = Self::new();
            }
            if self.new_entry {
                self.display = "0".into();
                self.new_entry = false;
            }
            if button == "." {
                if !self.display.contains('.') {
                    self.display.push('.');
                }
            } else if self.display == "0" {
                self.display = button.into();
            } else if self.display.len() < 24 {
                self.display.push_str(button);
            }
            return Ok(());
        }
        if self.error.is_some() {
            return Ok(());
        }
        let current: f64 = self
            .display
            .parse()
            .map_err(|error| format!("Invalid number: {error}"))?;
        if matches!(button, "+" | "-" | "*" | "/" | "=") {
            if let (Some(previous), Some(operator)) = (self.previous, self.operator)
                && !self.new_entry
            {
                let result = match operator {
                    '+' => previous + current,
                    '-' => previous - current,
                    '*' => previous * current,
                    '/' if current != 0.0 => previous / current,
                    '/' => {
                        self.error = Some("Cannot divide by zero".into());
                        self.previous = None;
                        self.operator = None;
                        return Ok(());
                    }
                    _ => return Err("Invalid calculator operation".into()),
                };
                if !result.is_finite() {
                    self.error = Some("Result is too large".into());
                    self.previous = None;
                    self.operator = None;
                    return Ok(());
                }
                self.display = result.to_string();
            }
            self.previous = if button == "=" {
                None
            } else {
                Some(
                    self.display
                        .parse()
                        .map_err(|error| format!("Invalid result: {error}"))?,
                )
            };
            self.operator = button.chars().next().filter(|operator| *operator != '=');
            self.new_entry = true;
            return Ok(());
        }
        Err("Unknown calculator button".into())
    }

    fn view(&self) -> Value {
        let display = self.error.as_deref().unwrap_or(&self.display);
        let expression = match (self.previous, self.operator) {
            (Some(previous), Some(operator)) => format!("{previous} {operator}"),
            _ => String::new(),
        };
        let row = |buttons: &[(&str, &str)]| {
            json!({"type": "button_row", "buttons": buttons.iter()
                .map(|(id, label)| json!({"id": id, "label": label}))
                .collect::<Vec<_>>()})
        };
        json!({"widgets": [
            {"type": "heading", "text": "Calculator"},
            {"type": "label", "text": expression},
            {"type": "heading", "text": display},
            row(&[("7", "7"), ("8", "8"), ("9", "9"), ("/", "/")]),
            row(&[("4", "4"), ("5", "5"), ("6", "6"), ("*", "*")]),
            row(&[("1", "1"), ("2", "2"), ("3", "3"), ("-", "-")]),
            row(&[("0", "0"), (".", "."), ("clear", "C"), ("+", "+")]),
            row(&[("=", "=")])
        ]})
    }
}

fn handler(request: &Value) -> Result<Value, String> {
    match request.get("method").and_then(Value::as_str) {
        Some("contributions") => Ok(json!({
            "tabs": [{"id": "calculator", "label": "Calculator"}]
        })),
        Some("render") if request["surface"] == "tab" && request["panel"] == "calculator" => {
            Ok(calculator()?.view())
        }
        Some("event") if request["surface"] == "tab" && request["panel"] == "calculator" => {
            let id = request["id"].as_str().ok_or("Missing calculator button")?;
            calculator()?.press(id)?;
            Ok(json!({}))
        }
        _ => Err("Unsupported calculator request".into()),
    }
}

fn calculator() -> Result<std::sync::MutexGuard<'static, Calculator>, String> {
    static CALCULATOR: OnceLock<Mutex<Calculator>> = OnceLock::new();
    CALCULATOR
        .get_or_init(|| Mutex::new(Calculator::new()))
        .lock()
        .map_err(|_| "Calculator state is unavailable".into())
}

extern "C" fn invoke(request: *const c_char) -> *const c_char {
    unsafe { anthem_plugin_sdk::invoke(request, handler) }
}

static DESCRIPTOR: Descriptor = Descriptor {
    size: DESCRIPTOR_SIZE,
    abi_version: 1,
    id: c"calculator".as_ptr(),
    name: c"Calculator".as_ptr(),
    author: c"Anthem Mod Manager".as_ptr(),
    version: c"1.0.0".as_ptr(),
    repository: c"".as_ptr(),
    description: c"A simple four-function calculator.".as_ptr(),
    invoke,
};

#[unsafe(no_mangle)]
pub extern "C" fn anthem_plugin_v1() -> *const Descriptor {
    &DESCRIPTOR
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calculate(buttons: &[&str]) -> Calculator {
        let mut calculator = Calculator::new();
        for button in buttons {
            calculator.press(button).unwrap();
        }
        calculator
    }

    #[test]
    fn performs_all_operations_and_chains_results() {
        for (buttons, expected) in [
            (vec!["7", "+", "2", "="], "9"),
            (vec!["7", "-", "2", "="], "5"),
            (vec!["7", "*", "2", "="], "14"),
            (vec!["7", "/", "2", "="], "3.5"),
            (vec!["2", "+", "3", "*", "4", "="], "20"),
            (vec![".", "5", "+", ".", "5", "="], "1"),
        ] {
            assert_eq!(calculate(&buttons).display, expected);
        }
    }

    #[test]
    fn handles_division_by_zero_and_recovers() {
        let mut calculator = calculate(&["1", "/", "0", "="]);
        assert_eq!(calculator.error.as_deref(), Some("Cannot divide by zero"));
        calculator.press("7").unwrap();
        assert_eq!(calculator.display, "7");
        assert!(calculator.error.is_none());
        calculator.press("clear").unwrap();
        assert_eq!(calculator.display, "0");
    }

    #[test]
    fn replaces_pending_operator_without_reusing_an_operand() {
        assert_eq!(calculate(&["7", "+", "*", "2", "="]).display, "14");
        assert_eq!(calculate(&["7", "+", "=", "3"]).display, "3");
    }
}
