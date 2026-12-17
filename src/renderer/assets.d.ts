/** A file the bundler copies beside the page; the import is its address. */
declare module '*.bin?url' {
  const address: string;
  export default address;
}
