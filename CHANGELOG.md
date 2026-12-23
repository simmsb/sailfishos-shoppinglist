# 0.1.6

- Added some logic to work around the possibility that a key appears in the 
  iroh kv store before the blob is synced, by reading the last working key when
  a blob fails to load. This seems to happen often if one device updates a list 
  item on an unreliable network, and then goes offline before it can write the blob.

# 0.1.5

- Fix the private key of an endpoint resetting every time. In 0.1.3 this
  somewhat worked as we would import from the ticket every time. But that was
  removed as we shouldn't be rejoining from the ticket every time.
- Enable mdns discovery
- Periodically request that iroh tries to connect to clients. Currently it gives
  up after one attempt. Normally this would be fine as it only fails if both
  clients start up without being able to see each other, but it turns out this
  can happen often.

# 0.1.4

- Swedish translation: @eson57
- Some internal cleanups

# 0.1.3

- Updated some wording to make it clear what is happening in the 'new list' and 'rename list' dialogs.
- After creating or importing a list, the list now opens.
- Newly added list items are now added to the bottom instead of the top.

# 0.1.2

- When adding an item, if the entered text contains newlines, each line becomes an item.
- On each line, `- ` and `+ ` are stripped from the start of each.
- This should make copying in 'lists' from other programs easier.

# 0.1.1

- Updated german translation

# 0.1.0

- Initial release
