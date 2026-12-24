import { useCallback } from 'react';

import type { ToastContent } from '@/components/primitives/Toast';
import { useToast } from '@/providers/toast-provider';
import { isUnexpectedFailure } from '@/services/api/problem';

const somethingWentWrong: ToastContent = {
  tone: 'error',
  title: 'Something went wrong',
  message: 'Please try again later.',
};

/** For user actions. An unreachable or failing server (5xx) is transient and
 * says nothing the user can fix, so it gets one generic toast instead of an
 * inline error. Returns true when the toast handled `cause`; 4xx problems and
 * app-raised errors stay the caller's to show with their specific copy. */
export function useFailureToast() {
  const showToast = useToast();

  return useCallback(
    (cause: unknown) => {
      if (!isUnexpectedFailure(cause)) return false;
      showToast(somethingWentWrong);

      return true;
    },
    [showToast],
  );
}
