import type { NetworkLastSeenResponse } from '@/types/manage'
import apiClient from '@/utils/axios'

export async function getNetworkLastSeen(networkId: string): Promise<NetworkLastSeenResponse> {
  const { data } = await apiClient.get<NetworkLastSeenResponse>(
    `/api/network/${encodeURIComponent(networkId)}/last-seen`,
  )
  return data
}
