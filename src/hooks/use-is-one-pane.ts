// Whether a list has the whole window to itself, and a row that is opened takes its place.

import { createContext, useContext } from 'react';

export const OnePane = createContext(false);

export const useIsOnePane = (): boolean => useContext(OnePane);
