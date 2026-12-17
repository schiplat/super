import { computed, onBeforeUnmount, ref, watch, type Ref } from 'vue'

/**
 * Dialog stacking layers.
 *
 * Every UiDialog used to share one z-index, so a dialog opened over another
 * (validation alert, confirm, nested picker) painted in DOM order: the parent
 * modal's overlay covered the child alert's panel, which made the alert look
 * like it never appeared. Each open dialog takes the next layer so later
 * dialogs always sit above earlier ones, and releases it when closed.
 *
 * Kept module-level (not inside the component) so every dialog instance
 * shares one stack.
 */
const DIALOG_Z_BASE = 200
const stack = ref<symbol[]>([])

export function useDialogLayer(open: Ref<boolean>) {
  const id = Symbol('dialog-layer')

  function release() {
    stack.value = stack.value.filter((item) => item !== id)
  }

  watch(
    open,
    (isOpen) => {
      if (!isOpen) {
        release()
        return
      }
      if (!stack.value.includes(id)) stack.value = [...stack.value, id]
    },
    { immediate: true },
  )
  onBeforeUnmount(release)

  const layer = computed(() => stack.value.indexOf(id))
  const overlayZ = computed(() => DIALOG_Z_BASE + Math.max(0, layer.value) * 2)
  const contentZ = computed(() => overlayZ.value + 1)

  return { overlayZ, contentZ }
}
