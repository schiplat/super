<script setup lang="ts">
import UiButton from '@/components/ui/UiButton.vue';
import apiClient from '@/api/client';
import { type NotificationConfig } from '@/types/notification';
import { onMounted, onUnmounted, provide, reactive, ref, type Ref } from 'vue';
import { RouterLink, RouterView, useRoute } from 'vue-router';
import { Plus } from 'lucide-vue-next';

export type NotifyHeaderAction = {
  label: string;
  onClick: () => void;
  variant?: 'default' | 'outline' | 'secondary' | 'ghost' | 'destructive';
} | null;

/** Tab badge counts, filled by the layout on mount and kept fresh by each tab. */
export type NotifyCounts = {
  webhooks: number | null;
  rules: number | null;
};

const route = useRoute();
const headerAction = ref<NotifyHeaderAction>(null);
const counts = reactive<NotifyCounts>({ webhooks: null, rules: null });

provide('notifyHeaderAction', headerAction as Ref<NotifyHeaderAction>);
provide('notifyCounts', counts);

onMounted(async () => {
  try {
    const res = await apiClient.get<NotificationConfig>('/api/v1/system/notify');
    counts.webhooks = res.data.channels?.length ?? 0;
    counts.rules = res.data.inhibition_rules?.length ?? 0;
  } catch {
    // Tab badges are decorative; the tab views surface load errors themselves.
  }
});

onUnmounted(() => {
  headerAction.value = null;
});

const tabs = [
  { to: '/settings/notify/webhooks', label: 'Webhooks', match: '/settings/notify/webhooks', count: 'webhooks' },
  { to: '/settings/notify/rules', label: 'Inhibition rules', match: '/settings/notify/rules', count: 'rules' },
  { to: '/settings/notify/delivery', label: 'Delivery', match: '/settings/notify/delivery', count: null },
] as const;

function isActive(match: string): boolean {
  return route.path === match || route.path.startsWith(`${match}/`);
}
</script>

<template>
  <div class="max-w-6xl mx-auto py-6 space-y-5">
    <div class="flex items-start justify-between gap-4">
      <div>
        <h1 class="text-xl font-bold tracking-tight">Notification Settings</h1>
        <p class="text-sm text-muted-foreground mt-1">Webhook alerts for process and system events.</p>
      </div>
      <UiButton
        v-if="headerAction"
        size="sm"
        class="gap-1.5 shrink-0"
        :variant="headerAction.variant || 'default'"
        @click="headerAction.onClick"
      >
        <Plus class="w-3.5 h-3.5" />
        {{ headerAction.label }}
      </UiButton>
    </div>

    <div class="inline-flex p-0.5 rounded-lg bg-muted/80 gap-0.5 self-start" role="tablist" aria-label="Notification sections">
      <RouterLink
        v-for="tab in tabs"
        :key="tab.to"
        :to="tab.to"
        role="tab"
        :aria-selected="isActive(tab.match)"
        class="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-md text-sm font-medium transition-colors"
        :class="isActive(tab.match) ? 'bg-card text-foreground shadow-[0_1px_2px_hsl(220_20%_20%/0.08)]' : 'text-muted-foreground hover:text-foreground'"
      >
        {{ tab.label }}
        <span
          v-if="tab.count && counts[tab.count] !== null"
          class="inline-flex h-[18px] min-w-[18px] items-center justify-center rounded-full px-1.5 text-[11px] tabular-nums"
          :class="isActive(tab.match) ? 'bg-primary/10 text-primary' : 'bg-foreground/5 text-muted-foreground'"
        >
          {{ counts[tab.count] }}
        </span>
      </RouterLink>
    </div>

    <RouterView />
  </div>
</template>
