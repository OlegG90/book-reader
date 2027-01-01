// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { initBrightness, keyHint, pollOauthAnswer } from './platform'

vi.mock('@tauri-apps/api/core', () => ({ addPluginListener: vi.fn(), invoke: vi.fn() }))
vi.mock('@tauri-apps/api/app', () => ({ onBackButtonPress: vi.fn() }))

describe('pollOauthAnswer', () => {
  beforeEach(() => {
    vi.useFakeTimers()
  })

  afterEach(() => {
    vi.useRealTimers()
  })

  const tick = (ms = 1500) => vi.advanceTimersByTimeAsync(ms)

  it('finishes on the first answer and stops', async () => {
    const take = vi.fn<() => Promise<string | null>>().mockResolvedValueOnce(null).mockResolvedValueOnce('url')
    const finish = vi.fn<() => Promise<void>>().mockResolvedValue(undefined)
    pollOauthAnswer(take, finish)
    await tick()
    expect(take).toHaveBeenCalledTimes(1)
    expect(finish).not.toHaveBeenCalled()
    await tick()
    expect(take).toHaveBeenCalledTimes(2)
    expect(finish).toHaveBeenCalledTimes(1)
    expect(finish).toHaveBeenCalledWith('url')
    await tick()
    await tick()
    expect(take).toHaveBeenCalledTimes(2)
  })

  it('gives up after the misses run out', async () => {
    const take = vi.fn<() => Promise<string | null>>().mockResolvedValue(null)
    const finish = vi.fn<() => Promise<void>>().mockResolvedValue(undefined)
    pollOauthAnswer(take, finish, 3)
    await tick()
    await tick()
    await tick()
    expect(take).toHaveBeenCalledTimes(3)
    expect(finish).not.toHaveBeenCalled()
    await tick()
    await tick()
    expect(take).toHaveBeenCalledTimes(3)
  })

  it('stops early on the returned stopper', async () => {
    const take = vi.fn<() => Promise<string | null>>().mockResolvedValue(null)
    const finish = vi.fn<() => Promise<void>>().mockResolvedValue(undefined)
    const stop = pollOauthAnswer(take, finish)
    await tick()
    stop()
    await tick()
    await tick()
    expect(take).toHaveBeenCalledTimes(1)
    expect(finish).not.toHaveBeenCalled()
  })

  it('counts a failed take as a miss', async () => {
    const take = vi.fn<() => Promise<string | null>>().mockRejectedValue(new Error('no backend'))
    const finish = vi.fn<() => Promise<void>>().mockResolvedValue(undefined)
    pollOauthAnswer(take, finish, 2)
    await tick()
    await tick()
    expect(take).toHaveBeenCalledTimes(2)
    expect(finish).not.toHaveBeenCalled()
    await tick()
    expect(take).toHaveBeenCalledTimes(2)
  })
})

describe('initBrightness', () => {
  type Brightness = { free(x: number, y: number): boolean; show(percent: number | null): void }
  const page = window as unknown as { brightness?: Brightness }

  afterEach(() => {
    vi.useRealTimers()
    vi.unstubAllGlobals()
    vi.resetModules()
    delete page.brightness
  })

  it('answers the phone and shows the level for a moment', async () => {
    vi.useFakeTimers()
    vi.stubGlobal('navigator', { userAgent: 'Android' })
    vi.resetModules()
    const phone = await import('./platform')
    const label = document.createElement('div')
    label.hidden = true
    // The bars take the top 60 px of this page.
    phone.initBrightness(label, (_x, y) => y > 60)
    expect(page.brightness?.free(10, 300)).toBe(true)
    expect(page.brightness?.free(10, 30)).toBe(false)

    page.brightness?.show(45)
    expect(label.hidden).toBe(false)
    expect(label.textContent).toBe('Brightness: 45%')
    vi.advanceTimersByTime(700)
    page.brightness?.show(null)
    expect(label.textContent).toBe('Brightness: as the phone')
    vi.advanceTimersByTime(700)
    expect(label.hidden).toBe(false)
    vi.advanceTimersByTime(100)
    expect(label.hidden).toBe(true)
  })

  it('leaves the keys out of the tooltips, and only the keys', async () => {
    vi.stubGlobal('navigator', { userAgent: 'Android' })
    vi.resetModules()
    const phone = await import('./platform')
    expect(phone.keyHint('Contents (T)')).toBe('Contents')
    expect(phone.keyHint('Settings (Ctrl+,)')).toBe('Settings')
    expect(phone.keyHint('Scrolled (page scale)')).toBe('Scrolled (page scale)')
    expect(keyHint('Contents (T)')).toBe('Contents (T)')
  })

  it('does nothing on the desktop', () => {
    initBrightness(document.createElement('div'), () => true)
    expect(page.brightness).toBeUndefined()
  })
})
