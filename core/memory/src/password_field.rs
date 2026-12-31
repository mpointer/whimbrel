//! Whether a text field's label or id says it holds a password (#1546). A field stops being marked as a password by the system
//! once "show password" is on, so the Windows shell also asks this about each field a person can type in, and leaves out one that
//! says so. Never ask it about links, buttons or headings: "Forgot password?" is ordinary text.
//!
//! The same rules as the Mac's `AXTextWalker.namesPassword`: change both together.

/// Found anywhere in a label, so "newPassword2" and "txtPwd" count. No accents: labels are folded.
const PARTS: &[&str] =
    &["password", "passwd", "pwd", "passcode", "passphrase", "passwort", "kennwort", "contrasena", "motdepasse", "palavrapasse"];
/// Only as whole words: "senha" is also inside the Portuguese "desenhar", and "pass" in "compass".
const WORDS: &[&str] = &["pass", "senha", "senhas", "passworter", "kennworter"];

pub fn label_says_password(label: &str) -> bool {
    // "novaSenha" is two words.
    let mut text = String::with_capacity(label.len() + 8);
    let mut after_lowercase = false;
    for c in label.chars() {
        // A combining accent belongs to the letter before it.
        if ('\u{300}'..='\u{36f}').contains(&c) {
            continue;
        }
        if c.is_uppercase() && after_lowercase {
            text.push(' ');
        }
        after_lowercase = c.is_lowercase();
        if c.is_alphabetic() {
            text.extend(c.to_lowercase().map(without_accent));
        } else {
            text.push(' ');
        }
    }
    let joined: String = text.split_whitespace().collect();
    PARTS.iter().any(|p| joined.contains(p)) || text.split_whitespace().any(|w| WORDS.contains(&w))
}

/// The accented letters the words above can be written with.
fn without_accent(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' => 'a',
        'è' | 'é' | 'ê' | 'ë' => 'e',
        'ñ' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
        _ => c,
    }
}

#[cfg(test)]
mod tests {
    use super::label_says_password;

    #[test]
    fn password_labels_and_ids_in_each_language() {
        for l in [
            "Password", "Enter your password", "confirmPassword", "new_password", "passWord", "Passcode", "user-pwd", "txtPwd", "Passwort eingeben",
            "Passwörter", "Kennwort", "Kennwörter", "Contraseña", "Contrasen\u{303}a", "contrasena", "Mot de passe", "mot_de_passe", "Senha",
            "novaSenha", "pass", "user_pass", "Palavra-passe",
        ] {
            assert!(label_says_password(l), "{l}");
        }
    }

    #[test]
    fn ordinary_labels_are_not_passwords() {
        for l in ["", "Search", "User name", "Your opinion", "Desenhar", "Passenger name", "Palabras clave", "Compass heading", "Passport number", "Email"] {
            assert!(!label_says_password(l), "{l}");
        }
    }
}
