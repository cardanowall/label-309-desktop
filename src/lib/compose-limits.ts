// How large a record can be. A Cardano transaction takes 16384 bytes at most, and the core
// leaves the difference to everything in it that is not the record.
export const MAX_RECORD_BYTES = 14000;
