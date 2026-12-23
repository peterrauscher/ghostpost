import {
  createContext,
  type ReactNode,
  useCallback,
  useContext,
  useState,
} from 'react';

import {
  Toast,
  toastKey,
  type ToastContent,
} from '@/components/primitives/Toast';

type ShowToast = (toast: ToastContent) => void;

const ToastContext = createContext<ShowToast | null>(null);

/** One toast slot above every screen. A different toast replaces the current
 * one; the same toast again keeps it up and restarts its timer. */
export function ToastProvider({ children }: { children: ReactNode }) {
  const [shown, setShown] = useState<{
    toast: ToastContent;
    revision: number;
  } | null>(null);

  const show = useCallback<ShowToast>((toast) => {
    setShown((current) => ({
      toast,
      revision: (current?.revision ?? 0) + 1,
    }));
  }, []);

  const hidden = useCallback(() => setShown(null), []);

  return (
    <ToastContext.Provider value={show}>
      {children}
      {shown ? (
        <Toast
          key={toastKey(shown.toast)}
          toast={shown.toast}
          revision={shown.revision}
          onHidden={hidden}
        />
      ) : null}
    </ToastContext.Provider>
  );
}

export function useToast() {
  const value = useContext(ToastContext);

  if (!value) throw new Error('useToast must be used inside ToastProvider');

  return value;
}
