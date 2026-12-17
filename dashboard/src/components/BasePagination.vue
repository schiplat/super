<script setup lang="ts">
import { computed } from 'vue';
import { ChevronRight } from 'lucide-vue-next';

const props = withDefaults(defineProps<{
  total: number;
  page?: number;
  pageSize?: number;
  pageSizeOptions?: number[];
  disabled?: boolean;
  /** Optional unit shown after the total, e.g. "channels". */
  noun?: string;
  /** Drop the outer border/padding when the caller already provides it. */
  bare?: boolean;
}>(), {
  page: 1,
  pageSize: 10,
  pageSizeOptions: () => [10, 20, 50, 100],
  disabled: false,
  noun: '',
  bare: false,
});

const emit = defineEmits<{
  (e: 'update:page', value: number): void;
  (e: 'update:pageSize', value: number): void;
}>();

const displayOptions = computed(() => {
  const opts = new Set(props.pageSizeOptions);
  if (props.pageSize) opts.add(props.pageSize);
  return Array.from(opts).sort((a, b) => a - b);
});

const totalPages = computed(() => Math.max(1, Math.ceil(props.total / props.pageSize)));
const currentPage = computed(() => Math.min(Math.max(props.page, 1), totalPages.value));
const start = computed(() => (props.total === 0 ? 0 : (currentPage.value - 1) * props.pageSize + 1));
const end = computed(() => Math.min(start.value + props.pageSize - 1, props.total));

function changePage(newPage: number) {
  if (newPage >= 1 && newPage <= totalPages.value && !props.disabled && newPage !== currentPage.value) {
    emit('update:page', newPage);
  }
}

function changePageSize(e: Event) {
  emit('update:pageSize', Number((e.target as HTMLSelectElement).value));
  emit('update:page', 1);
}
</script>

<template>
  <div
    class="flex flex-wrap items-center justify-between gap-3 text-xs text-muted-foreground"
    :class="bare ? '' : 'border-t border-border/40 px-5 py-2.5'"
  >
    <span class="inline-flex flex-wrap items-center gap-1.5 tabular-nums">
      <slot name="summary">
        Showing {{ start }}–{{ end }} of {{ total }}<template v-if="noun"> {{ noun }}</template>
      </slot>
      <slot name="extra" />
    </span>
    <div class="flex items-center gap-1.5">
      <select
        :value="pageSize"
        :disabled="disabled"
        aria-label="Rows per page"
        class="field-control field-control-sm !w-auto !text-xs"
        @change="changePageSize"
      >
        <option v-for="opt in displayOptions" :key="opt" :value="opt">{{ opt }} / page</option>
      </select>
      <button
        type="button"
        class="inline-flex h-7 w-7 items-center justify-center rounded-lg border border-border bg-card text-muted-foreground transition-colors hover:bg-muted/50 hover:text-foreground disabled:opacity-35"
        :disabled="currentPage <= 1 || disabled"
        aria-label="Previous page"
        @click="changePage(currentPage - 1)"
      >
        <ChevronRight class="w-3.5 h-3.5 rotate-180" />
      </button>
      <span class="px-1.5 tabular-nums">{{ currentPage }} / {{ totalPages }}</span>
      <button
        type="button"
        class="inline-flex h-7 w-7 items-center justify-center rounded-lg border border-border bg-card text-muted-foreground transition-colors hover:bg-muted/50 hover:text-foreground disabled:opacity-35"
        :disabled="currentPage >= totalPages || disabled"
        aria-label="Next page"
        @click="changePage(currentPage + 1)"
      >
        <ChevronRight class="w-3.5 h-3.5" />
      </button>
    </div>
  </div>
</template>
