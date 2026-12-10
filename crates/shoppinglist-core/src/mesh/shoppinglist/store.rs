use std::{collections::BTreeMap, time::Duration};

use chrono::{DateTime, Utc};
use iroh_blobs::Hash;
use iroh_docs::store::Query;
use itertools::Itertools;
use n0_error::{Result, StackResultExt, StdResultExt as _};
use n0_future::{BufferedStreamExt, StreamExt};

use crate::models::{ShoppingListItem, ShoppingListItemId, ShoppingListItemIndex};

const META_PREFIX: &str = "org.simmsb.shoppinglist/meta/";
const ITEM_PREFIX: &str = "org.simmsb.shoppinglist/item/";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShoppingList {
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub items: BTreeMap<ShoppingListItemId, ShoppingListItem>,
}

#[derive(Clone)]
pub struct ShoppingListDB {
    doc: iroh_docs::api::Doc,
    blobs: iroh_blobs::api::Store,
    author: iroh_docs::AuthorId,
}

impl ShoppingListDB {
    pub fn new(
        doc: iroh_docs::api::Doc,
        blobs: iroh_blobs::api::Store,
        author: iroh_docs::AuthorId,
    ) -> Self {
        Self { doc, blobs, author }
    }

    async fn delete_value<K: serde::Serialize>(&self, key_prefix: &str, key: &K) -> Result<()> {
        let key_buf: Vec<u8> = key_prefix.to_string().into_bytes();
        let key_buf = postcard::to_extend(key, key_buf).anyerr()?;

        self.doc.del(self.author, key_buf).await?;

        Ok(())
    }

    #[tracing::instrument(skip(self))]
    async fn write_value<
        K: serde::Serialize + std::fmt::Debug,
        V: bilrost::Message + std::fmt::Debug,
    >(
        &self,
        key_prefix: &str,
        key: &K,
        value: &V,
    ) -> Result<()> {
        let key_buf: Vec<u8> = key_prefix.to_string().into_bytes();
        let key_buf = postcard::to_extend(key, key_buf).anyerr()?;

        let value = value.encode_to_vec();

        tracing::trace!("Writing value: {value:?}");

        self.doc.set_bytes(self.author, key_buf, value).await?;

        Ok(())
    }

    #[tracing::instrument(skip(self))]
    async fn read_value<K: serde::Serialize + std::fmt::Debug, V: bilrost::OwnedMessage>(
        &self,
        key_prefix: &str,
        key: &K,
    ) -> Result<Option<V>> {
        let key_buf: Vec<u8> = key_prefix.to_string().into_bytes();
        let key_buf = postcard::to_extend(key, key_buf).anyerr()?;

        let q = Query::single_latest_per_key()
            .key_exact(key_buf)
            .include_empty();

        let Some(entry) = self.doc.get_one(q).await? else {
            return Ok(None);
        };
        entry.validate_empty().anyerr()?;

        if entry.content_len() == 0 {
            return Ok(None);
        }

        let data = self.blobs.get_bytes(entry.content_hash()).await.anyerr()?;

        tracing::trace!("Read value: {data:?}");

        Ok(Some(V::decode(data).anyerr()?))
    }

    #[tracing::instrument(skip(self))]
    async fn get_blob_bytes_with_retries(
        &self,
        content_hash: Hash,
    ) -> Result<bytes::Bytes, iroh_blobs::api::ExportBaoError> {
        for _ in 0..10 {
            match self.blobs.get_bytes(content_hash).await {
                Ok(bytes) => return Ok(bytes),
                Err(err) if is_transient_export_error(&err) => {}
                Err(err) => return Err(err),
            };

            tracing::trace!("Getting blob failed, retrying in 10ms");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        self.blobs.get_bytes(content_hash).await
    }

    /// Read values with a prefix. If we find keys for which decode fails, we
    /// delete them and try again. Somehow iroh can put us in a state where a
    /// key exists but a blob doesn't :(
    async fn read_and_try_to_unfuck_prefixed_values<V: bilrost::OwnedMessage + std::fmt::Debug>(
        &self,
        key_prefix: &str,
    ) -> Result<Vec<V>> {
        for _ in 0..10 {
            enum FuckedOrFine<T> {
                ThisKeyWasFucked {
                    key: Vec<u8>,
                    err: iroh_blobs::api::ExportBaoError,
                },
                AllGood(T),
            }

            let q = Query::single_latest_per_key()
                .key_prefix(key_prefix.as_bytes())
                .include_empty();

            let results: Vec<FuckedOrFine<V>> = self
                .doc
                .get_many(q)
                .await?
                .map(async |entry| {
                    let entry = entry?;

                    entry.validate_empty().anyerr()?;

                    if entry.content_len() == 0 {
                        return Ok(None);
                    }

                    let bytes = match self.get_blob_bytes_with_retries(entry.content_hash()).await {
                        Ok(bytes) => bytes,
                        Err(err) => {
                            return Ok(Some(FuckedOrFine::ThisKeyWasFucked {
                                key: entry.key().to_vec(),
                                err,
                            }));
                        }
                    };

                    V::decode(bytes)
                        .anyerr()
                        .map(|x| Some(FuckedOrFine::AllGood(x)))
                })
                .buffered_unordered(10)
                .filter_map(|x| x.transpose())
                .try_collect()
                .await?;

            let (fucked_keys, fine_values): (Vec<_>, Vec<_>) =
                results.into_iter().partition_map(|x| match x {
                    FuckedOrFine::ThisKeyWasFucked { key, err } => {
                        itertools::Either::Left((key, err))
                    }
                    FuckedOrFine::AllGood(x) => itertools::Either::Right(x),
                });

            if fucked_keys.is_empty() {
                return Ok(fine_values);
            }

            tracing::error!("Some keys link to blobs we can't decode. Attempting to recover.");

            for (key, err) in fucked_keys {
                tracing::error!("We got a fucked key: {key:?}, with the reason: {err:?}");

                let q: Query = Query::all().key_exact(&key).build();

                let all = self
                    .doc
                    .get_many(q)
                    .await?
                    .then(async |entry: Result<iroh_docs::Entry, _>| {
                        let entry = entry.ok()?;

                        entry.validate_empty().ok()?;

                        if entry.content_len() == 0 {
                            return None;
                        }

                        let key_date = entry.timestamp();

                        let bytes = self
                            .get_blob_bytes_with_retries(entry.content_hash())
                            .await
                            .ok()?;

                        let value = V::decode(bytes).ok()?;

                        Some((key_date, value))
                    })
                    .filter_map(|x| x)
                    .collect::<Vec<_>>()
                    .await;

                let last_working_for_key = all.into_iter().max_by_key(|(ts, _)| *ts);

                if let Some((_, last_working_value)) = last_working_for_key {
                    tracing::warn!("Restoring key {key:?} to value: {last_working_value:?}");
                    self.doc
                        .set_bytes(self.author, key, last_working_value.encode_to_vec())
                        .await?;
                } else {
                    tracing::warn!("No prior working key for {key:?}, therefore we're deleting it");
                    self.doc.del(self.author, key).await?;
                }
            }

            tracing::debug!("Tried to unfuck keys, trying again now");
        }

        n0_error::bail_any!("Too many fucked keys :/")
    }

    pub async fn read_shopping_list(&self) -> Result<ShoppingList> {
        self.read_shoppinglist().await
    }

    pub async fn rename_item(&self, id: ShoppingListItemId, name: &str) -> Result<()> {
        let mut item = self.read_item(id).await?.context("Item doesn't exist")?;
        item.name = name.to_owned();

        self.insert_item(&item).await?;

        Ok(())
    }

    pub async fn set_completed(
        &self,
        id: ShoppingListItemId,
        completed_at: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let mut item = self.read_item(id).await?.context("Item doesn't exist")?;
        item.completed_at = completed_at;

        self.insert_item(&item).await?;

        Ok(())
    }

    pub async fn set_index(
        &self,
        id: ShoppingListItemId,
        index: ShoppingListItemIndex,
    ) -> Result<()> {
        let mut item = self.read_item(id).await?.context("Item doesn't exist")?;
        item.index = index;

        self.insert_item(&item).await?;

        Ok(())
    }

    pub async fn restore_items(&self, items: &[ShoppingListItem]) -> Result<()> {
        for item in items {
            self.insert_item(item).await?;
        }

        Ok(())
    }

    pub async fn clear_completed(&self) -> Result<()> {
        let items = self
            .read_all_items()
            .await?
            .into_iter()
            .filter(|i| i.completed_at.is_some());

        for completed_item in items {
            self.delete_item(completed_item.id).await?;
        }

        Ok(())
    }

    pub async fn read_shoppinglist(&self) -> Result<ShoppingList> {
        let meta = self.read_meta().await?;
        let items = self.read_all_items().await?;

        Ok(ShoppingList {
            name: meta
                .as_ref()
                .map(|row| row.name.clone())
                .unwrap_or_default(),
            created_at: meta.as_ref().map(|row| row.created_at).unwrap_or_default(),
            items: items.into_iter().map(|v| (v.id, v)).collect(),
        })
    }

    pub async fn read_meta(&self) -> Result<Option<MetaRow>> {
        self.read_value::<_, MetaRow>(META_PREFIX, &()).await
    }

    pub async fn write_meta(&self, name: &str) -> Result<()> {
        let row = MetaRow {
            name: name.to_owned(),
            created_at: Utc::now(),
            version: 1,
        };

        self.write_value::<_, MetaRow>(META_PREFIX, &(), &row)
            .await?;

        Ok(())
    }

    #[tracing::instrument(skip(self))]
    pub async fn insert_item(&self, item: &ShoppingListItem) -> Result<()> {
        self.write_value::<_, ShoppingListItem>(ITEM_PREFIX, &item.id, item)
            .await?;

        Ok(())
    }

    #[tracing::instrument(skip(self))]
    pub async fn read_item(&self, id: ShoppingListItemId) -> Result<Option<ShoppingListItem>> {
        self.read_value::<_, ShoppingListItem>(ITEM_PREFIX, &id)
            .await
    }

    #[tracing::instrument(skip(self))]
    pub async fn read_all_items(&self) -> Result<Vec<ShoppingListItem>> {
        self.read_and_try_to_unfuck_prefixed_values::<ShoppingListItem>(ITEM_PREFIX)
            .await
    }

    pub async fn delete_item(&self, id: ShoppingListItemId) -> Result<()> {
        self.delete_value(ITEM_PREFIX, &id).await?;

        Ok(())
    }
}

#[derive(Debug, bilrost::Message)]
pub struct MetaRow {
    pub name: String,
    pub created_at: DateTime<Utc>,

    // I don't really have a good provision for schema updates yet, this'll have to do for now
    pub version: u32,
}

fn is_transient_export_error(err: &iroh_blobs::api::ExportBaoError) -> bool {
    use std::error::Error;
    use std::io;

    let mut current: Option<&(dyn Error + 'static)> = Some(err);
    while let Some(src) = current {
        if let Some(io_err) = src.downcast_ref::<io::Error>() {
            match io_err.kind() {
                io::ErrorKind::Interrupted
                | io::ErrorKind::WouldBlock
                | io::ErrorKind::TimedOut
                | io::ErrorKind::WriteZero
                | io::ErrorKind::NotFound => return true,
                io::ErrorKind::PermissionDenied => return false,
                _ => {}
            }
        }
        current = src.source();
    }

    false
}
