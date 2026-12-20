<script lang="ts">
  // A stand-in view for Lazy.test.ts.
  let { label, onpick }: { label: string; onpick: (value: string) => void } =
    $props();
</script>

<button type="button" data-probe onclick={() => onpick(label)}>{label}</button>
