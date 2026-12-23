<script lang="ts">
  import Dialog from "./Dialog.svelte";
  import { msg } from "./i18n";

  /** Confirmation dialog for deleting an item locally or everywhere (shared by ItemCard & ItemDetail). */
  let {
    secret,
    onlocal,
    oneverywhere,
    oncancel,
  }: {
    secret: boolean;
    onlocal: () => void;
    oneverywhere: () => void;
    oncancel: () => void;
  } = $props();
</script>

<Dialog
  plain
  title={msg.detail.deleteTitle}
  message={secret ? msg.detail.deleteSecretMessage : msg.detail.deleteMessage}
  secondaryLabel={msg.card.deleteLocal}
  onsecondary={onlocal}
  confirmLabel={msg.card.deleteEverywhere}
  onconfirm={oneverywhere}
  {oncancel}
/>
