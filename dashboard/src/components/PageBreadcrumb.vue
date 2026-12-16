<script setup lang="ts">
import { RouterLink } from 'vue-router'
import { ChevronRight } from 'lucide-vue-next'

defineProps<{
  items: { label: string; to?: string }[]
}>()
</script>

<template>
  <nav aria-label="Breadcrumb" class="mb-3 flex min-w-0 items-center gap-1.5 text-xs">
    <template v-for="(item, i) in items" :key="i">
      <ChevronRight v-if="i > 0" class="h-3.5 w-3.5 shrink-0 text-muted-foreground/40" />
      <RouterLink
        v-if="item.to && i < items.length - 1"
        :to="item.to"
        class="-mx-1 shrink-0 rounded px-1 py-0.5 font-medium text-muted-foreground transition-colors hover:bg-muted/60 hover:text-foreground"
      >
        {{ item.label }}
      </RouterLink>
      <span v-else class="truncate font-semibold text-foreground" :title="item.label">{{ item.label }}</span>
    </template>
  </nav>
</template>
