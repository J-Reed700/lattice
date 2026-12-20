import { apiCall } from '@/shared/ipc/transport';
import type { ApiResult, UpdateInfo, VersionInfo } from '@/types';

export const updatesApi = {
  /** Returns app version and build metadata. */
  getVersionInfo: async (): Promise<ApiResult<VersionInfo>> =>
    apiCall('get_version_info'),

  /**
   * Checks for application updates.
   * Queries the update server for newer versions.
   *
   * @returns Update information with available version and download URL
   */
  checkForUpdates: async (): Promise<ApiResult<UpdateInfo>> =>
    apiCall('check_for_updates'),
};
