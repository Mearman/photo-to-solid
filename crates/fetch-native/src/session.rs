//! `NSURLSession`, the client of iOS, in a session that keeps no cache, cookies, or credentials.

use std::sync::OnceLock;

use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_foundation::{
    NSData, NSError, NSHTTPURLResponse, NSMutableURLRequest, NSString, NSURL,
    NSURLRequestCachePolicy, NSURLSession, NSURLSessionConfiguration, NSURLSessionDataDelegate,
    NSURLSessionDataTask, NSURLSessionDelegate, NSURLSessionTask, NSURLSessionTaskDelegate,
};

use crate::waiting::{Arrived, Sent};

struct Held {
    sent: Sent,
    /// Whether the answer was handed on, which stands before its content.
    answered: OnceLock<()>,
}

define_class!(
    // SAFETY: `NSObject` asks nothing of its subclasses, and this one does not implement `Drop`.
    #[unsafe(super(NSObject))]
    #[ivars = Held]
    struct Delegate;

    // SAFETY: the protocol asks for nothing further.
    unsafe impl NSObjectProtocol for Delegate {}

    // SAFETY: as above.
    unsafe impl NSURLSessionDelegate for Delegate {}

    // SAFETY: the method has the signature that the protocol declares.
    unsafe impl NSURLSessionTaskDelegate for Delegate {
        #[unsafe(method(URLSession:task:didCompleteWithError:))]
        fn ended(&self, _: &NSURLSession, task: &NSURLSessionTask, error: Option<&NSError>) {
            let last = match error {
                Some(error) => Err(error.localizedDescription().to_string()),
                None => {
                    self.answer(task);
                    Ok(Arrived::End)
                }
            };
            // Nobody waits for the end of a download that was given up.
            drop(self.ivars().sent.send(last));
        }
    }

    // SAFETY: the method has the signature that the protocol declares.
    unsafe impl NSURLSessionDataDelegate for Delegate {
        #[unsafe(method(URLSession:dataTask:didReceiveData:))]
        fn arrived(&self, _: &NSURLSession, task: &NSURLSessionDataTask, data: &NSData) {
            self.answer(task);
            let piece = Arrived::Piece(data.to_vec());
            if self.ivars().sent.send(Ok(piece)).is_err() {
                task.cancel();
            }
        }
    }
);

impl Delegate {
    fn new(sent: Sent) -> Retained<Self> {
        let answered = OnceLock::new();
        let own = Self::alloc().set_ivars(Held { sent, answered });
        // SAFETY: `NSObject` has this initialiser.
        #[allow(unsafe_code)]
        unsafe {
            msg_send![super(own), init]
        }
    }

    /// Hands on how the answer begins, once.
    fn answer(&self, task: &NSURLSessionTask) {
        if self.ivars().answered.set(()).is_err() {
            return;
        }
        let response = task.response();
        let response = response.and_then(|response| response.downcast::<NSHTTPURLResponse>().ok());
        // The response's own `MIMEType` guesses a type for an answer that names none.
        let named = NSString::from_str("Content-Type");
        let media_type = response
            .as_ref()
            .and_then(|response| response.valueForHTTPHeaderField(&named));
        let status = response.and_then(|response| u16::try_from(response.statusCode()).ok());
        let answer = status
            .map(|status| Arrived::Answer {
                status,
                media_type: media_type.map(|kind| kind.to_string()),
            })
            .ok_or_else(|| "the answer has no status".to_owned());
        if self.ivars().sent.send(answer).is_err() {
            task.cancel();
        }
    }
}

/// Starts to fetch an address, and hands on what arrives. The system refuses every redirection to an address that is not secure.
#[allow(unsafe_code)]
pub fn start(address: &str, sent: Sent) -> Result<(), String> {
    let url = NSURL::URLWithString(&NSString::from_str(address));
    let url = url.ok_or("the registry has no address that the system reads")?;
    let settings = NSURLSessionConfiguration::ephemeralSessionConfiguration();
    settings.setURLCache(None);
    settings.setURLCredentialStorage(None);
    settings.setHTTPShouldSetCookies(false);
    settings.setRequestCachePolicy(NSURLRequestCachePolicy::ReloadIgnoringLocalCacheData);
    let request = NSMutableURLRequest::requestWithURL(&url);
    for (name, value) in [
        ("User-Agent", "weight-client"),
        ("Cache-Control", "no-cache, no-store"),
    ] {
        let (name, value) = (NSString::from_str(name), NSString::from_str(value));
        request.setValue_forHTTPHeaderField(Some(&value), &name);
    }
    let delegate = Delegate::new(sent);
    let own = ProtocolObject::from_ref(&*delegate);
    // SAFETY: the session calls its delegate on a queue of its own, one call at a time, and the delegate can be used from any thread.
    let session = unsafe {
        NSURLSession::sessionWithConfiguration_delegate_delegateQueue(&settings, Some(own), None)
    };
    session.dataTaskWithRequest(&request).resume();
    // The session holds its delegate until its only task has ended.
    session.finishTasksAndInvalidate();
    Ok(())
}
