// SPDX-License-Identifier: GPL-3.0-only
//! The client certificate (ClientCertificate.kt): one for the whole app, offered to servers behind a
//! proxy that asks for one (mutual TLS). Android keeps it in its certificate store and remembers its
//! name; here the certificate and key are kept in the keyring, with the name in the settings folder.

use std::collections::HashMap;

use crate::i18n::t;

fn attrs() -> HashMap<&'static str, String> {
    HashMap::from([("application", crate::app_id().to_string()), ("kind", "client-certificate".to_string())])
}

fn name_path() -> std::path::PathBuf {
    gtk::glib::user_config_dir().join("memoctrl").join("client-certificate-name")
}

/// The name of the certificate in use, if one is.
pub fn selected_name() -> Option<String> {
    std::fs::read_to_string(name_path()).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Turns a PKCS#12 (.p12/.pfx) or PEM file into the PEM the client uses.
pub fn to_pem(bytes: &[u8], password: &str) -> Result<String, String> {
    if let Ok(text) = std::str::from_utf8(bytes) {
        if text.contains("-----BEGIN") {
            if reqwest::Identity::from_pem(text.as_bytes()).is_err() {
                return Err(t("The file needs both the certificate and its private key.").into());
            }
            return Ok(text.to_string());
        }
    }
    let ks = p12_keystore::KeyStore::from_pkcs12(bytes, password, p12_keystore::Pkcs12ImportPolicy::Relaxed).map_err(|_| t("Couldn't open the certificate. Is the password right?").to_string())?;
    let (_, chain) = ks.private_key_chain().ok_or_else(|| t("The file needs both the certificate and its private key.").to_string())?;
    let mut out = pem::encode(&pem::Pem::new("PRIVATE KEY", chain.key().as_der().to_vec()));
    for c in chain.certs() {
        out.push_str(&pem::encode(&pem::Pem::new("CERTIFICATE", c.as_der().to_vec())));
    }
    Ok(out)
}

/// Uses [pem] from now on for every server, under [name].
pub async fn select(pem: String, name: String) -> bool {
    let Some(kr) = crate::keyring_open().await else { return false };
    kr.unlock().await.ok();
    if kr.create_item("MemoCtrl client certificate", &attrs(), pem.as_bytes().to_vec(), true).await.is_err() {
        return false;
    }
    let p = name_path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(p, name);
    crate::api::set_client_certificate(Some(pem));
    true
}

/// "Stop using the certificate".
pub async fn clear() {
    if let Some(kr) = crate::keyring_open().await {
        let _ = kr.delete(&attrs()).await;
    }
    let _ = std::fs::remove_file(name_path());
    crate::api::set_client_certificate(None);
}

/// At start: the saved certificate goes to the HTTP client.
pub async fn load() {
    if selected_name().is_none() {
        return;
    }
    let Some(kr) = crate::keyring_open().await else { return };
    kr.unlock().await.ok();
    let Ok(items) = kr.search_items(&attrs()).await else { return };
    let Some(item) = items.first() else { return };
    if let Ok(s) = item.secret().await {
        if let Ok(pem) = String::from_utf8(s.to_vec()) {
            crate::api::set_client_certificate(Some(pem));
        }
    }
}
