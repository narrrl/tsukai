import type { Home } from './types'

/** What keeps the service from its work, the worst first. */
export function troubles(home: Home): string[] {
  const list: string[] = []
  if (!home.proton && home.followed) list.push('Not signed in to Proton. Downloads wait until you do, under Settings.')
  if (!home.engine) list.push(`Nothing is downloaded: ${home.engine_error}`)
  else if (!home.engine.ready) list.push('Nothing is downloaded: the VPN is down.')
  else if (!home.engine.device) list.push('Downloads run without a VPN. Every peer sees this server’s address.')
  else if (!home.engine.forwarded) list.push('The VPN forwards no port, so fewer peers can be reached.')
  if (home.mail_error) list.push(`Mail is not sent: ${home.mail_error}`)
  for (const error of home.scan_errors) list.push(`A library could not be read. ${error}`)
  for (const text of silent(home, 2)) list.push(text)
  return list
}

/** Sites that have failed more than `often` times in a row, each once. */
export function silent(home: Home, often: number): string[] {
  const failed = home.feeds.filter((feed) => feed.state.failures > often)
  return [...new Map(failed.map((feed) => [new URL(feed.url).host, feed.state.error]))].map(([host, error]) => `${host} does not answer: ${error}`)
}
