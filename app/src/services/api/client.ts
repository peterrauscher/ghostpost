import { Platform } from 'react-native';
import { createApiClient } from './client-core';
import { getBearerToken, setBearerToken } from './session';

const configuredBase = process.env.EXPO_PUBLIC_API_URL;

if (!configuredBase) throw new Error('EXPO_PUBLIC_API_URL is required');

export const API_BASE_URL = configuredBase.replace(/\/$/, '');

const client = createApiClient({
  baseUrl: API_BASE_URL,
  platform: Platform.OS,
  getBearerToken,
  setBearerToken,
  fetch: (input, init) => fetch(input, init),
});

export const apiRequest = client.apiRequest;

export type { ApiRequestOptions } from './client-core';
