//! The provider over an in-memory store: what it reads, keeps and refuses, and that no value
//! reaches an error or a `Debug`.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use ai6::SecretFields;
use ai6::directorates::q::secret_kind::{SecretKeeper, SecretStoreError};
use ai6::guatiao::Status;
use ai6::guatiao::library::ProviderError;
use ai6_secret_system::{Store, StoreError, SystemSecrets};
use zeroize::Zeroizing;

const PLANTED: &str = "planted-0451-value";

#[derive(Default)]
struct Memory {
    entries: Mutex<BTreeMap<(String, String), String>>,
    /// When set, every call fails with this text.
    broken: Mutex<Option<String>>,
}

impl Store for Memory {
    fn get(&self, service: &str, key: &str) -> Result<Option<Zeroizing<String>>, StoreError> {
        if let Some(why) = self.broken.lock().unwrap().clone() {
            return Err(StoreError(why));
        }
        Ok(self
            .entries
            .lock()
            .unwrap()
            .get(&(service.to_owned(), key.to_owned()))
            .cloned()
            .map(Zeroizing::new))
    }

    fn put(&self, service: &str, key: &str, value: &str) -> Result<(), StoreError> {
        if let Some(why) = self.broken.lock().unwrap().clone() {
            return Err(StoreError(why));
        }
        self.entries
            .lock()
            .unwrap()
            .insert((service.to_owned(), key.to_owned()), value.to_owned());
        Ok(())
    }
}

fn keeper(service: &str, memory: &Arc<Memory>) -> SecretKeeper {
    let provider = SystemSecrets::with_store(service, memory.clone()).unwrap();
    SecretKeeper::new(Box::new(provider)).unwrap()
}

fn text(error: &ProviderError) -> String {
    format!("{} {error:?}", error.message)
}

#[test]
fn a_kept_value_is_read_back_under_its_service_only() {
    let memory = Arc::new(Memory::default());
    let ai6 = keeper("ai6", &memory);
    let other = keeper("another-program", &memory);
    ai6.store("forge token", &SecretFields::default(), PLANTED, None)
        .unwrap();

    let read = ai6.read("forge token", &SecretFields::default()).unwrap();
    assert_eq!(read.value.expose(), PLANTED);
    let missing = other
        .read("forge token", &SecretFields::default())
        .err()
        .unwrap();
    assert_eq!(missing.status, Status::GUATIAO_ERR_NOT_FOUND);
}

#[test]
fn a_value_is_replaced_by_the_next_store() {
    let memory = Arc::new(Memory::default());
    let keeper = keeper("ai6", &memory);
    for value in ["first", "second"] {
        keeper
            .store("k", &SecretFields::default(), value, None)
            .unwrap();
    }
    assert_eq!(
        keeper
            .read("k", &SecretFields::default())
            .unwrap()
            .value
            .expose(),
        "second"
    );
}

#[test]
fn the_provider_declares_no_field_and_refuses_one() {
    let memory = Arc::new(Memory::default());
    let keeper = keeper("ai6", &memory);
    assert!(keeper.fields().is_empty());
    let mut fields = serde_json::Map::new();
    fields.insert("field".to_owned(), "password".into());
    let fields = SecretFields::new(fields);
    assert!(keeper.check_fields(&fields).is_err());
    let refused = keeper.read("k", &fields).err().unwrap();
    assert_eq!(refused.status, Status::GUATIAO_ERR_BAD_VALUE);
    let refused = keeper.store("k", &fields, PLANTED, None).err().unwrap();
    assert!(!format!("{refused:?}").contains(PLANTED));
}

#[test]
fn a_revision_is_refused_because_none_is_kept() {
    let memory = Arc::new(Memory::default());
    let keeper = keeper("ai6", &memory);
    let refused = keeper
        .store("k", &SecretFields::default(), PLANTED, Some("1"))
        .err()
        .unwrap();
    match refused {
        SecretStoreError::Failed(error) => {
            assert_eq!(error.status, Status::GUATIAO_ERR_BAD_VALUE);
            assert!(!text(&error).contains(PLANTED));
        }
        other => panic!("{other:?}"),
    }
    assert!(memory.entries.lock().unwrap().is_empty());
}

#[test]
fn an_empty_or_unnamed_entry_is_refused() {
    let memory = Arc::new(Memory::default());
    let keeper = keeper("ai6", &memory);
    for key in ["", "  ", "a\nb"] {
        let refused = keeper.read(key, &SecretFields::default()).err().unwrap();
        assert_eq!(refused.status, Status::GUATIAO_ERR_BAD_VALUE, "{key:?}");
    }
    assert!(
        keeper
            .store("k", &SecretFields::default(), "", None)
            .is_err()
    );
    memory
        .entries
        .lock()
        .unwrap()
        .insert(("ai6".to_owned(), "empty".to_owned()), String::new());
    let empty = keeper
        .read("empty", &SecretFields::default())
        .err()
        .unwrap();
    assert_eq!(empty.status, Status::GUATIAO_ERR_BAD_VALUE);
}

#[test]
fn a_failing_store_is_an_error_and_no_error_or_debug_holds_a_value() {
    let memory = Arc::new(Memory::default());
    let keeper = keeper("ai6", &memory);
    keeper
        .store("k", &SecretFields::default(), PLANTED, None)
        .unwrap();
    *memory.broken.lock().unwrap() = Some("the store is locked".to_owned());
    let failed = keeper.read("k", &SecretFields::default()).err().unwrap();
    assert_eq!(failed.status, Status::GUATIAO_ERR_INTERNAL);
    assert!(!text(&failed).contains(PLANTED));
    let failed = keeper
        .store("k", &SecretFields::default(), PLANTED, None)
        .err()
        .unwrap();
    assert!(!format!("{failed:?} {failed}").contains(PLANTED));

    let provider = SystemSecrets::with_store("ai6", memory.clone()).unwrap();
    assert!(!format!("{provider:?} {keeper:?}").contains(PLANTED));
}

#[test]
fn a_service_must_name_a_namespace() {
    let memory = Arc::new(Memory::default());
    assert!(SystemSecrets::with_store(" ", memory).is_err());
}
