<script lang="ts">
  import Dialog from "./Dialog.svelte";
  import { format, msg } from "./i18n";

  /**
   * Before hidden content goes to a contact, from the composer or from an item (`spec/contacts-v1.md` 7.6): who
   * it goes to and what that means. Nothing of the content is named. Windows Hello comes next, asked by Rust.
   */
  let { name, onconfirm, oncancel }: { name: string; onconfirm: () => void; oncancel: () => void } = $props();
</script>

<Dialog
  title={format(msg.contacts.recipientConfirmHiddenTitle, { name })}
  message={format(msg.contacts.recipientConfirmHiddenBody, { name })}
  confirmLabel={msg.composer.send}
  neutral
  {onconfirm}
  {oncancel}
/>
