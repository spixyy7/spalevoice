/** Start recognition as soon as the gate closes. At most two uploads run
 * together. Consume the results and turn boundaries in the order spoken,
 * even when a short correction transcribes faster than the original. */
export class VoiceTurns {
  private slots = [Promise.resolve(), Promise.resolve()];
  private slot = 0;
  private tail = Promise.resolve();

  segment<T>(recognise: () => Promise<T>, accept: (value: T) => void, fail: (reason: unknown) => void): Promise<void> {
    const i = this.slot;
    this.slot = 1 - i;
    const result = this.slots[i].then(recognise);
    this.slots[i] = result.then(() => {}, () => {});
    return this.tail = this.tail.then(() => result.then(accept, fail));
  }

  end(send: () => Promise<void>): Promise<void> {
    return this.tail = this.tail.then(send);
  }
}
