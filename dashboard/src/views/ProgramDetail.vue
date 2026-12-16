<script setup lang="ts">
import { computed, onMounted } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import ProcessDetailDrawer from '@/components/ProcessDetailDrawer.vue'
import PageBreadcrumb from '@/components/PageBreadcrumb.vue'
import { useProgramStore } from '@/stores/program'

const route = useRoute()
const router = useRouter()
const store = useProgramStore()

const processId = computed(() => String(route.params.id ?? ''))

const programName = computed(() => {
  const p = store.programs.find(p => p.id === processId.value)
  return p?.name || processId.value.slice(0, 8) || 'Program'
})

const breadcrumb = computed(() => [
  { label: 'Programs', to: '/programs' },
  { label: programName.value },
])

function back() {
  void router.push('/programs')
}

function changeProcess(id: string) {
  void router.replace(`/programs/${id}`)
}

// Deep link / refresh: the drawer's summary (name, status, pid) resolves from
// the program store, so the list must be fetched here too.
onMounted(() => {
  void store.fetchPrograms()
})
</script>

<template>
  <div class="flex h-[calc(100vh-5rem)] flex-col">
    <PageBreadcrumb :items="breadcrumb" class="shrink-0" />
    <div class="min-h-0 flex-1">
      <ProcessDetailDrawer
        :model-value="true"
        :process-id="processId"
        inline
        @update:model-value="back"
        @change-process="changeProcess"
      />
    </div>
  </div>
</template>
