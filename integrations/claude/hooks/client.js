// A trusted surface module. Claude's Client doesn't receive bracketed pastes
// or bursts reliably. Only the native AbovePrompt field accepts text.
export default function Review(props, surface) {
  const {Box, Text} = surface.elements
  const send = action => surface.post({event: props.event, ...action})
  surface.onPointer(({type, x, y}) => {
    if (type === 'down' && y >= 0 && y < props.rows.length) send({type: 'pointer', x, y})
  })
  surface.onKey(({key, ctrl, shift, meta}) => {
    if (ctrl || meta) return
    const command = {
      tab: shift ? 'prev' : 'next', up: 'up', down: 'down', left: 'left', right: 'right',
      pageup: 'page_up', pagedown: 'page_down', return: 'activate', space: 'toggle', ' ': 'toggle'
    }[key]
    if (typeof command === 'string') send({type: command})
  })
  const rows = props.rows.map(line => Text({bold: line.includes('› '), wrap: 'truncate', children: [line || ' ']}))
  rows.push(Text({dimColor: true, wrap: 'truncate', children: [
    props.note || 'Click controls · Edit text above prompt · Ctrl+X Tab for keyboard'
  ]}))
  return Box({flexDirection: 'column', children: rows})
}
