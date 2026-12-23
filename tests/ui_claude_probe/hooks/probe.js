// Deliberately exercise the old, unsupported Client-only text input path.
export function register(on) {
  on('ui.render', {component:'CodeBlock'}, ($, e, next) => {
    if (!e.props.isClosed || e.props.language !== 'tny-md') return next(e)
    const {Client} = $.ui.resolve(e)
    return Client({key:'probe',module:'./client.js',width:60,height:1,props:{}})
  })
}
