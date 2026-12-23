export default function Probe(_, surface) {
  const {Text} = surface.elements
  surface.onPointer(({type}) => {
    if (type === 'down') surface.setState({title:''})
  })
  surface.onKey(({key, ctrl, meta}) => {
    if (!ctrl && !meta && Array.from(key).length === 1) {
      surface.setState({title: surface.state.title + key})
    }
  })
  return Text({children: [surface.state ? 'Probe field [' + surface.state.title + ']' : 'Click for probe']})
}
