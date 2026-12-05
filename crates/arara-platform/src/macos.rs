//! Evento Apple `GURL` (abrir endereço) no macOS.
//!
//! Quando o Arara é o navegador padrão, o macOS abre links mandando esse
//! evento para o aplicativo (abrindo-o antes, se preciso). O winit não trata
//! esse evento, então registramos um tratador no `NSAppleEventManager`.
#![allow(unsafe_code)]

use std::ffi::{CStr, c_char};
use std::sync::OnceLock;

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, NSObject};
use objc2::{AllocAnyThread, define_class, msg_send, sel};

type Callback = Box<dyn Fn(String) + Send + Sync>;

static CALLBACK: OnceLock<Callback> = OnceLock::new();
static HANDLER: OnceLock<usize> = OnceLock::new();

/// `kInternetEventClass` e `kAEGetURL`: ambos `'GURL'`.
const GURL: u32 = u32::from_be_bytes(*b"GURL");
/// `keyDirectObject`: `'----'`.
const DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");

define_class!(
    // SAFETY: NSObject não exige nada de subclasses; não sobrescrevemos `dealloc`.
    #[unsafe(super(NSObject))]
    #[name = "AraraOpenUrlHandler"]
    struct Handler;

    impl Handler {
        // SAFETY: a assinatura bate com o seletor que o NSAppleEventManager
        // chama: dois NSAppleEventDescriptor, sem retorno.
        #[unsafe(method(handleGetURL:withReplyEvent:))]
        fn handle_get_url(&self, event: &AnyObject, _reply: &AnyObject) {
            if let Some(url) = url_of(event)
                && let Some(callback) = CALLBACK.get()
            {
                callback(url);
            }
        }
    }
);

impl Handler {
    fn new() -> Retained<Self> {
        let this = Self::alloc().set_ivars(());
        // SAFETY: `init` de NSObject, chamado uma vez num objeto recém-alocado.
        unsafe { msg_send![super(this), init] }
    }
}

/// Texto do parâmetro direto do evento (a URL).
fn url_of(event: &AnyObject) -> Option<String> {
    // SAFETY: `event` é um NSAppleEventDescriptor; os dois métodos existem
    // nele desde o macOS 10.0 e devolvem objetos autoliberados (ou nil).
    unsafe {
        let param: *mut AnyObject = msg_send![event, paramDescriptorForKeyword: DIRECT_OBJECT];
        let param = param.as_ref()?;
        let string: *mut AnyObject = msg_send![param, stringValue];
        let string = string.as_ref()?;
        let utf8: *const c_char = msg_send![string, UTF8String];
        if utf8.is_null() {
            return None;
        }
        Some(CStr::from_ptr(utf8).to_string_lossy().into_owned())
    }
}

pub fn register(callback: Callback) {
    let _ = CALLBACK.set(callback);
    // O tratador vive até o fim do processo (o gerenciador não o retém).
    let handler = *HANDLER.get_or_init(|| Retained::into_raw(Handler::new()) as usize) as *mut AnyObject;
    let Some(class) = AnyClass::get(c"NSAppleEventManager") else {
        return;
    };
    // SAFETY: `sharedAppleEventManager` sempre existe; o seletor registrado
    // é implementado por `Handler`, cujo objeto nunca é liberado.
    unsafe {
        let manager: *mut AnyObject = msg_send![class, sharedAppleEventManager];
        let Some(manager) = manager.as_ref() else {
            return;
        };
        let _: () = msg_send![
            manager,
            setEventHandler: handler,
            andSelector: sel!(handleGetURL:withReplyEvent:),
            forEventClass: GURL,
            andEventID: GURL
        ];
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn four_char_codes() {
        assert_eq!(super::GURL, 0x4755_524c);
        assert_eq!(super::DIRECT_OBJECT, 0x2d2d_2d2d);
    }
}
