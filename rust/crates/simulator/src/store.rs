//! What the simulated account contains. A request changes all of it that it means to, or nothing.

use std::collections::BTreeMap;

use serde::Serialize;
use serde::de::DeserializeOwned;
use tenkacloud_core::error::Result as Kept;

use crate::refusal::Answer;

/// Changed documents by their key; `None` for one that is gone.
pub type Changed = BTreeMap<String, Option<String>>;

/// Where the documents are kept beyond this process.
pub trait Journal {
    /// Keeps all of these changes, or none.
    fn commit(&self, changed: &Changed) -> Kept<()>;
}

/// For an account that ends with its process or page.
pub struct Forgetful;

impl Journal for Forgetful {
    fn commit(&self, _: &Changed) -> Kept<()> {
        Ok(())
    }
}

pub struct Store {
    documents: BTreeMap<String, String>,
    journal: Box<dyn Journal>,
}

impl Store {
    pub fn new(documents: BTreeMap<String, String>, journal: Box<dyn Journal>) -> Self {
        Self { documents, journal }
    }

    pub(crate) fn transaction<T>(
        &mut self,
        work: impl FnOnce(&mut Documents<'_>) -> Answer<T>,
    ) -> Answer<T> {
        let mut documents = Documents {
            kept: &self.documents,
            changed: Changed::new(),
        };
        let result = work(&mut documents)?;
        let changed = documents.changed;
        if changed.is_empty() {
            return Ok(result);
        }
        self.journal.commit(&changed)?;
        for (key, document) in changed {
            match document {
                Some(document) => self.documents.insert(key, document),
                None => self.documents.remove(&key),
            };
        }
        Ok(result)
    }
}

/// The documents as one request sees them.
pub(crate) struct Documents<'a> {
    kept: &'a BTreeMap<String, String>,
    changed: Changed,
}

impl Documents<'_> {
    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Answer<Option<T>> {
        let document = match self.changed.get(key) {
            Some(changed) => changed.as_ref(),
            None => self.kept.get(key),
        };
        Ok(document
            .map(|document| serde_json::from_str(document))
            .transpose()?)
    }
    pub fn put(&mut self, key: String, document: &impl Serialize) -> Answer<()> {
        let document = serde_json::to_string(document)?;
        self.changed.insert(key, Some(document));
        Ok(())
    }
    pub fn remove(&mut self, key: &str) {
        self.changed.insert(key.to_owned(), None);
    }
    pub fn remove_all(&mut self, prefix: &str) {
        let keys: Vec<String> = self.keys(prefix).into_iter().map(str::to_owned).collect();
        self.changed.extend(keys.into_iter().map(|key| (key, None)));
    }

    /// Whether anything was changed whose key begins with `prefix`.
    pub fn changed(&self, prefix: &str) -> bool {
        self.changed.keys().any(|key| key.starts_with(prefix))
    }

    fn keys(&self, prefix: &str) -> Vec<&str> {
        let range = |key: &&String| key.starts_with(prefix);
        let from = prefix.to_owned();
        let kept = self.kept.range(from.clone()..).map(|(key, _)| key);
        let kept = kept.take_while(range);
        let added = self.changed.range(from..).map(|(key, _)| key);
        let added = added.take_while(range);
        let mut keys: Vec<&str> = kept.chain(added).map(String::as_str).collect();
        keys.sort_unstable();
        keys.dedup();
        let present = |key: &&str| !matches!(self.changed.get(*key), Some(None));
        keys.into_iter().filter(present).collect()
    }
    pub fn count(&self, prefix: &str) -> usize {
        self.keys(prefix).len()
    }
    /// Every document whose key starts with `prefix`, in the order of the keys.
    pub fn list<T: DeserializeOwned>(&self, prefix: &str) -> Answer<Vec<T>> {
        let documents = self.keys(prefix).into_iter().map(|key| self.get(key));
        Ok(documents
            .collect::<Answer<Vec<_>>>()?
            .into_iter()
            .flatten()
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::refusal::Refusal;

    #[test]
    fn a_refused_request_changes_nothing() {
        let mut store = Store::new(BTreeMap::new(), Box::new(Forgetful));
        let done: Answer<()> = store.transaction(|documents| {
            documents.put("a/2".into(), &2)?;
            documents.put("a/1".into(), &1)?;
            documents.put("b".into(), &3)
        });
        assert_eq!(done, Ok(()));
        let refused: Answer<()> = store.transaction(|documents| {
            documents.remove("a/1");
            documents.put("a/3".into(), &3)?;
            assert_eq!(documents.list::<i64>("a/")?, [2, 3]);
            Err(Refusal::new(400, "No", "no"))
        });
        assert!(refused.is_err());
        let list = store.transaction(|documents| documents.list::<i64>("a/"));
        assert_eq!(list, Ok(vec![1, 2]));
    }
}
